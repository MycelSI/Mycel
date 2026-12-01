//! Dépôts par adresse unique : USDC sur Ethereum et USDG sur Robinhood Chain.
//!
//! **Parcours.** Le client demande un devis pour un crédit (par exemple 100 $). La passerelle
//! calcule en direct les frais de conversion (la part Chutes passera en TAO) et de réseau, et
//! répond : « envoie 101,31 USDC à telle adresse, valable 15 min ». L'adresse est neuve et ne
//! sert qu'à ce dépôt : c'est une adresse calculée à l'avance par le contrat
//! `MycelDepositFactory` (clone EIP-1167 créé par CREATE2). Elle n'existe pas encore sur la
//! blockchain, mais peut déjà recevoir des fonds, qui ne pourront aller qu'au collecteur.
//!
//! **Crédit.** Une tâche de fond lit le solde des adresses en attente, après assez de
//! confirmations, et crédite le compte. Un paiement en plusieurs fois, ou un complément envoyé
//! à la même adresse, est encore crédité pendant [`GRACE_SECS`] après l'expiration du devis.
//! Ensuite, le lien entre le compte et l'adresse est effacé, et l'adresse est balayée vers le
//! collecteur. Ce qui arrive après le balayage n'est plus crédité (l'adresse ne sert qu'une
//! fois) : les fonds restent récupérables par le collecteur seulement.
//!
//! **Pas de signature.** Comme chaque adresse ne sert qu'une fois, le paiement peut venir d'une
//! plateforme d'échange ou de n'importe quel portefeuille.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha3::{Digest, Keccak256};
use tokio::sync::Mutex;

use crate::billing::{Ledger, NANO, PendingInvoice};

/// Durée de validité d'un devis.
pub const QUOTE_TTL_SECS: u64 = 15 * 60;
/// Une adresse sans paiement est oubliée ce délai après l'expiration du devis.
pub const FORGET_AFTER_SECS: u64 = 7 * 24 * 3600;
/// Après l'expiration du devis, un dépôt crédité reste relié à son compte pendant ce délai :
/// un complément envoyé à la même adresse est encore crédité. L'adresse est balayée ensuite.
pub const GRACE_SECS: u64 = 24 * 3600;
/// Crédit minimal et maximal par dépôt, en dollars. Plafond bas tant que le contrat n'a pas
/// été audité.
pub const MIN_CREDIT_USD: f64 = 5.0;
pub const MAX_CREDIT_USD: f64 = 1_000.0;
/// Taux de conversion acceptés d'une source externe (TAO Intents, Across), en points de base :
/// hors de cette plage, la réponse est jugée fausse et aucun devis n'est fait.
pub const MAX_RATE_BPS: i64 = crate::executor::MAX_CONVERSION_BPS;
/// Part du crédit convertie en TAO pour Chutes, dans le pire cas (modèles ×1,5).
pub const CONVERTED_SHARE_NUM: i64 = 2;
pub const CONVERTED_SHARE_DEN: i64 = 3;
/// Taille de lot de référence pour estimer le coût de conversion : on convertit par lots.
pub const REFERENCE_BATCH_USD: u64 = 1000;
/// Marge de sécurité sur les taux de conversion (mouvements de prix entre le devis et le lot).
pub const SAFETY_BPS: i64 = 25;
/// Gas d'un balayage : création du clone puis transfert du jeton (mesuré : 106 000 au plus
/// avec un jeton simple ; marge pour USDC et USDG).
pub const SWEEP_GAS: u64 = 150_000;
/// Fréquence de lecture des adresses en attente.
pub const WATCH_EVERY: Duration = Duration::from_secs(20);
/// Les adresses dont le devis a expiré sont relues un tour sur ce nombre (environ 5 min).
pub const SLOW_EVERY: u64 = 15;

const TAO_INTENTS_QUOTER: &str = "https://www.tao.com/api/v1/intents/quotes";
const ACROSS_FEES: &str = "https://app.across.to/api/suggested-fees";
const CHAINLINK_ETH_USD: &str = "0x5f4ec3df9cbd43714fe2740f5e3616155c5b8419";
pub const USDC_ETHEREUM: &str = "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48";
pub const USDG_ROBINHOOD: &str = "0x5fc5360d0400a0fd4f2af552add042d716f1d168";
const NATIVE: &str = "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE";
/// Compte de développement public (« Alice ») : sert seulement à demander des devis indicatifs.
const QUOTE_PLACEHOLDER_SS58: &str = "5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY";
const QUOTE_PLACEHOLDER_EVM: &str = "0x1111111111111111111111111111111111111111";

// ---------------------------------------------------------------------------
// Moyens de paiement
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum Method {
    #[serde(rename = "ethereum:usdc")]
    EthereumUsdc,
    #[serde(rename = "robinhood:usdg")]
    RobinhoodUsdg,
}

impl Method {
    pub const ALL: [Method; 2] = [Method::EthereumUsdc, Method::RobinhoodUsdg];

    pub fn id(self) -> &'static str {
        match self {
            Method::EthereumUsdc => "ethereum:usdc",
            Method::RobinhoodUsdg => "robinhood:usdg",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.id() == s)
    }

    pub fn chain_id(self) -> u64 {
        match self {
            Method::EthereumUsdc => 1,
            Method::RobinhoodUsdg => 4663,
        }
    }

    pub fn token(self) -> &'static str {
        match self {
            Method::EthereumUsdc => USDC_ETHEREUM,
            Method::RobinhoodUsdg => USDG_ROBINHOOD,
        }
    }

    pub fn symbol(self) -> &'static str {
        match self {
            Method::EthereumUsdc => "USDC",
            Method::RobinhoodUsdg => "USDG",
        }
    }

    /// Confirmations avant crédit.
    pub fn confirmations(self) -> u64 {
        match self {
            // Environ 2 min 30.
            Method::EthereumUsdc => 12,
            Method::RobinhoodUsdg => 20,
        }
    }

    fn env_suffix(self) -> &'static str {
        match self {
            Method::EthereumUsdc => "ETHEREUM",
            Method::RobinhoodUsdg => "ROBINHOOD",
        }
    }

    fn default_rpc(self) -> &'static str {
        match self {
            Method::EthereumUsdc => "https://ethereum-rpc.publicnode.com",
            Method::RobinhoodUsdg => "https://rpc.mainnet.chain.robinhood.com",
        }
    }
}

/// Une chaîne configurée : sa fabrique d'adresses de dépôt et son nœud.
#[derive(Clone)]
pub struct ChainCfg {
    pub method: Method,
    pub rpc: String,
    pub factory: [u8; 20],
    /// Lue sur la blockchain au démarrage (`implementation()`).
    pub implementation: [u8; 20],
}

pub struct Config {
    pub chains: Vec<ChainCfg>,
    /// Nœud Ethereum pour le prix Chainlink et le gas (même si l'USDC Ethereum est désactivé).
    pub rpc_ethereum: String,
}

impl Config {
    /// Lit `MYCEL_DEPOSIT_FACTORY_{ETHEREUM,ROBINHOOD}` et `MYCEL_RPC_{…}`, puis l'implémentation
    /// de chaque fabrique sur la blockchain. Aucune fabrique : dépôts par adresse désactivés.
    pub async fn load(http: &reqwest::Client) -> Result<Option<Self>, String> {
        let rpc_ethereum = crate::env_set("MYCEL_RPC_ETHEREUM")
            .unwrap_or_else(|| Method::EthereumUsdc.default_rpc().into());
        let mut chains = Vec::new();
        for method in Method::ALL {
            let Some(f) = crate::env_set(&format!("MYCEL_DEPOSIT_FACTORY_{}", method.env_suffix()))
            else {
                continue;
            };
            let factory = parse_address(f.trim()).ok_or_else(|| {
                format!(
                    "MYCEL_DEPOSIT_FACTORY_{} : adresse 0x… attendue",
                    method.env_suffix()
                )
            })?;
            let rpc = crate::env_set(&format!("MYCEL_RPC_{}", method.env_suffix()))
                .unwrap_or_else(|| method.default_rpc().into());
            // implementation()
            let out = eth_call(http, &rpc, &hex_addr(&factory), "0x5c60da1b", "latest")
                .await
                .map_err(|_| format!("fabrique {} injoignable", method.id()))?;
            let implementation = word_address(&out)
                .ok_or_else(|| format!("fabrique {} : implementation() illisible", method.id()))?;
            chains.push(ChainCfg {
                method,
                rpc,
                factory,
                implementation,
            });
        }
        if chains.is_empty() {
            return Ok(None);
        }
        Ok(Some(Self {
            chains,
            rpc_ethereum,
        }))
    }

    pub fn chain(&self, method: Method) -> Option<&ChainCfg> {
        self.chains.iter().find(|c| c.method == method)
    }
}

// ---------------------------------------------------------------------------
// Adresses de dépôt (CREATE2 d'un clone EIP-1167)
// ---------------------------------------------------------------------------

fn keccak(data: &[u8]) -> [u8; 32] {
    Keccak256::digest(data).into()
}

/// Code de création du clone, identique à `MycelDepositFactory.cloneCode()`.
pub fn clone_code(implementation: &[u8; 20]) -> Vec<u8> {
    let mut code = hex::decode("3d602d80600a3d3981f3363d3d373d3d3d363d73").expect("hex");
    code.extend_from_slice(implementation);
    code.extend_from_slice(&hex::decode("5af43d82803e903d91602b57fd5bf3").expect("hex"));
    code
}

/// Adresse de dépôt pour `salt`, identique à `MycelDepositFactory.addressOf(salt)`.
pub fn deposit_address(factory: &[u8; 20], implementation: &[u8; 20], salt: &[u8; 32]) -> [u8; 20] {
    let mut buf = Vec::with_capacity(85);
    buf.push(0xff);
    buf.extend_from_slice(factory);
    buf.extend_from_slice(salt);
    buf.extend_from_slice(&keccak(&clone_code(implementation)));
    let h = keccak(&buf);
    h[12..].try_into().expect("20 octets")
}

pub fn parse_address(s: &str) -> Option<[u8; 20]> {
    hex::decode(s.strip_prefix("0x")?).ok()?.try_into().ok()
}

pub fn hex_addr(a: &[u8; 20]) -> String {
    format!("0x{}", hex::encode(a))
}

fn word_address(word: &str) -> Option<[u8; 20]> {
    let h = word.strip_prefix("0x")?;
    if h.len() != 64 || !h[..24].bytes().all(|b| b == b'0') {
        return None;
    }
    let a: [u8; 20] = hex::decode(&h[24..]).ok()?.try_into().ok()?;
    (a != [0; 20]).then_some(a)
}

// ---------------------------------------------------------------------------
// Lecture de la blockchain
// ---------------------------------------------------------------------------

async fn rpc(
    http: &reqwest::Client,
    url: &str,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value, ()> {
    let body = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    let v: serde_json::Value = http
        .post(url)
        .json(&body)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|_| ())?
        .json()
        .await
        .map_err(|_| ())?;
    if !v["error"].is_null() {
        return Err(());
    }
    Ok(v["result"].clone())
}

async fn eth_call(
    http: &reqwest::Client,
    url: &str,
    to: &str,
    data: &str,
    block: &str,
) -> Result<String, ()> {
    rpc(
        http,
        url,
        "eth_call",
        serde_json::json!([{"to": to, "data": data}, block]),
    )
    .await?
    .as_str()
    .map(String::from)
    .ok_or(())
}

fn quantity(v: &serde_json::Value) -> Option<u128> {
    let h = v.as_str()?.strip_prefix("0x")?;
    if h.is_empty() || h.len() > 32 {
        return None;
    }
    u128::from_str_radix(h, 16).ok()
}

fn word(s: &str, i: usize) -> Option<u128> {
    let h = s.strip_prefix("0x")?;
    let w = h.get(64 * i..64 * (i + 1))?;
    if !w[..32].bytes().all(|b| b == b'0') {
        return None;
    }
    u128::from_str_radix(&w[32..], 16).ok()
}

/// Solde d'un jeton à une adresse, à un bloc donné.
async fn balance_of(
    http: &reqwest::Client,
    url: &str,
    token: &str,
    owner: &[u8; 20],
    block: u64,
) -> Result<u128, ()> {
    let data = format!("0x70a08231{:0>64}", hex::encode(owner));
    let out = eth_call(http, url, token, &data, &format!("0x{block:x}")).await?;
    word(&out, 0).ok_or(())
}

/// Prix ETH/USD de Chainlink, en nano-dollars par ETH.
async fn eth_usd_nano(http: &reqwest::Client, rpc_ethereum: &str) -> Result<u128, ()> {
    let out = eth_call(
        http,
        rpc_ethereum,
        CHAINLINK_ETH_USD,
        "0xfeaf968c",
        "latest",
    )
    .await?;
    let answer = word(&out, 1).ok_or(())?;
    let updated = word(&out, 3).ok_or(())? as u64;
    let now = unix_now();
    if answer == 0 || now.saturating_sub(updated) > 3600 {
        return Err(());
    }
    // 8 décimales → 9.
    Ok(answer * 10)
}

pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Frais
// ---------------------------------------------------------------------------

/// Taux mesurés en direct, gardés quelques minutes.
#[derive(Clone, Copy, Debug)]
struct Rates {
    /// TAO Intents (USDC Ethereum → TAO natif), pour un lot de référence.
    conversion_bps: i64,
    /// Across (USDG Robinhood → USDC Ethereum), pour un lot de référence. Absent si Across ne
    /// répond pas ou demande trop : seuls les dépôts en USDG sont alors suspendus.
    across_bps: Option<i64>,
    eth_usd_nano: u128,
    /// Prix du gas par chaîne, en wei.
    gas_price_ethereum: u128,
    gas_price_robinhood: Option<u128>,
}

#[derive(Default)]
pub struct RateCache(Mutex<Option<(Instant, Rates)>>);

const RATES_TTL: Duration = Duration::from_secs(120);

async fn tao_intents_bps(http: &reqwest::Client) -> Result<i64, ()> {
    let body = serde_json::json!({
        "originChainId": "1",
        "destinationChainId": "964",
        "inputTokenAddress": USDC_ETHEREUM,
        "outputTokenAddress": NATIVE,
        "inputAmount": (REFERENCE_BATCH_USD * 1_000_000).to_string(),
        "userAddress": QUOTE_PLACEHOLDER_EVM,
        "subtensor": {"side": "destination", "operation": "transfer_tao",
                      "recipientColdkey": QUOTE_PLACEHOLDER_SS58},
        "fillDeadline": unix_now() + 300,
    });
    let v: serde_json::Value = http
        .post(TAO_INTENTS_QUOTER)
        .json(&body)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|_| ())?
        .error_for_status()
        .map_err(|_| ())?
        .json()
        .await
        .map_err(|_| ())?;
    sane_bps(v["fees"]["effectiveRateBps"].as_i64().ok_or(())?)
}

/// Refuse un taux négatif ou démesuré : un devis trop bas ferait perdre de l'argent à Mycel.
fn sane_bps(bps: i64) -> Result<i64, ()> {
    (0..=MAX_RATE_BPS).contains(&bps).then_some(bps).ok_or(())
}

async fn across_bps(http: &reqwest::Client) -> Result<i64, ()> {
    let amount = REFERENCE_BATCH_USD * 1_000_000;
    let url = format!(
        "{ACROSS_FEES}?inputToken={USDG_ROBINHOOD}&outputToken={USDC_ETHEREUM}\
         &originChainId=4663&destinationChainId=1&amount={amount}"
    );
    let v: serde_json::Value = http
        .get(url)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|_| ())?
        .error_for_status()
        .map_err(|_| ())?
        .json()
        .await
        .map_err(|_| ())?;
    let fee: u128 = v["totalRelayFee"]["total"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .ok_or(())?;
    let bps = i64::try_from((fee * 10_000).div_ceil(u128::from(amount))).map_err(|_| ())?;
    sane_bps(bps)
}

impl RateCache {
    async fn get(&self, http: &reqwest::Client, cfg: &Config) -> Result<Rates, ()> {
        let mut c = self.0.lock().await;
        if let Some((at, r)) = *c
            && at.elapsed() < RATES_TTL
        {
            return Ok(r);
        }
        let robinhood_rpc = cfg
            .chain(Method::RobinhoodUsdg)
            .map(|c| c.rpc.clone())
            .unwrap_or_else(|| Method::RobinhoodUsdg.default_rpc().into());
        let (conv, across, price, g_eth, g_rh) = tokio::join!(
            tao_intents_bps(http),
            across_bps(http),
            eth_usd_nano(http, &cfg.rpc_ethereum),
            rpc(
                http,
                &cfg.rpc_ethereum,
                "eth_gasPrice",
                serde_json::json!([])
            ),
            rpc(http, &robinhood_rpc, "eth_gasPrice", serde_json::json!([])),
        );
        let r = Rates {
            // TAO Intents injoignable : on compte le coût maximal accepté, puisque ChangeNOW
            // peut convertir à sa place. Le client paie un peu plus, le service reste ouvert.
            conversion_bps: conv.unwrap_or(MAX_RATE_BPS),
            across_bps: across.ok(),
            eth_usd_nano: price?,
            gas_price_ethereum: quantity(&g_eth?).ok_or(())?,
            gas_price_robinhood: g_rh.ok().as_ref().and_then(quantity),
        };
        *c = Some((Instant::now(), r));
        Ok(r)
    }
}

/// Détail des frais d'un dépôt, en nano-dollars.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Fees {
    pub conversion: i64,
    pub network: i64,
}

impl Fees {
    pub fn total(&self) -> i64 {
        self.conversion + self.network
    }
}

/// Frais pour `credit` nano-dollars de crédit, d'après des taux mesurés. `None` si un taux
/// propre à ce moyen de paiement manque.
fn fees_for(method: Method, credit: i64, r: &Rates) -> Option<Fees> {
    let converted = credit * CONVERTED_SHARE_NUM / CONVERTED_SHARE_DEN;
    let bps = r.conversion_bps
        + SAFETY_BPS
        + match method {
            Method::EthereumUsdc => 0,
            Method::RobinhoodUsdg => r.across_bps?,
        };
    let conversion = ((converted * bps) as u128).div_ceil(10_000) as i64;
    let gas_price = match method {
        Method::EthereumUsdc => r.gas_price_ethereum,
        Method::RobinhoodUsdg => r.gas_price_robinhood?,
    };
    // wei × nano$/ETH / 10¹⁸
    let network = (u128::from(SWEEP_GAS) * gas_price * r.eth_usd_nano).div_ceil(10u128.pow(18));
    Some(Fees {
        conversion,
        network: i64::try_from(network).unwrap_or(i64::MAX),
    })
}

/// Montant à envoyer, en unités du jeton (6 décimales), arrondi au centime supérieur.
pub fn send_units(credit: i64, fees: &Fees) -> u128 {
    let nano = (credit + fees.total()).max(0) as u128;
    // 1 unité = 1000 nano-dollars ; 1 centime = 10 000 unités.
    nano.div_ceil(1000).div_ceil(10_000) * 10_000
}

/// Crédit pour `received` unités, au prorata du devis (`send` unités pour `credit`).
/// Un paiement incomplet est crédité de ce qui est arrivé moins les frais du devis.
pub fn credit_for(received: u128, send: u128, credit: i64) -> i64 {
    if received >= send {
        i64::try_from(received * credit as u128 / send).unwrap_or(i64::MAX)
    } else {
        let fees = send as i128 * 1000 - credit as i128;
        (received as i128 * 1000 - fees).max(0) as i64
    }
}

// ---------------------------------------------------------------------------
// Devis
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
pub enum QuoteError {
    Disabled,
    Invalid(&'static str),
    Rates,
    Storage,
    /// Trop de devis ouverts (par compte ou au total).
    TooMany,
}

#[derive(Serialize)]
pub struct Quote {
    pub invoice: String,
    pub method: Method,
    pub chain_id: u64,
    pub token: &'static str,
    pub symbol: &'static str,
    pub address: String,
    /// Montant exact à envoyer, en unités du jeton (6 décimales).
    pub send_units: String,
    /// Le même, lisible : « 101.31 ».
    pub send_amount: String,
    pub credit_usd: f64,
    pub conversion_fee_usd: f64,
    pub network_fee_usd: f64,
    pub total_fee_usd: f64,
    pub expires_at: u64,
    pub confirmations: u64,
}

fn usd(n: i64) -> f64 {
    n as f64 / NANO as f64
}

#[allow(clippy::too_many_arguments)]
pub async fn quote(
    http: &reqwest::Client,
    cfg: &Config,
    rates: &RateCache,
    ledger: &Ledger,
    account: &crate::billing::AccountId,
    method: Method,
    credit_usd: f64,
    ttl_secs: u64,
    // Sel imposé (recharge automatique : le contrat choisit l'adresse). Sinon, tiré au hasard.
    fixed_salt: Option<[u8; 32]>,
) -> Result<Quote, QuoteError> {
    let chain = cfg.chain(method).ok_or(QuoteError::Disabled)?;
    if !credit_usd.is_finite() || !(MIN_CREDIT_USD..=MAX_CREDIT_USD).contains(&credit_usd) {
        return Err(QuoteError::Invalid("crédit hors limites"));
    }
    // Au centime.
    let credit = ((credit_usd * 100.0).round() as i64) * (NANO / 100);
    let r = rates.get(http, cfg).await.map_err(|_| QuoteError::Rates)?;
    let fees = fees_for(method, credit, &r).ok_or(QuoteError::Rates)?;
    let send = send_units(credit, &fees);
    let mut salt = [0u8; 32];
    let mut id = [0u8; 16];
    match fixed_salt {
        Some(s) => salt = s,
        None => getrandom::fill(&mut salt).map_err(|_| QuoteError::Storage)?,
    }
    getrandom::fill(&mut id).map_err(|_| QuoteError::Storage)?;
    let expires_at = unix_now() + ttl_secs;
    let created = ledger
        .create_invoice(
            &id,
            &salt,
            method.id(),
            account,
            send,
            credit,
            fees.conversion,
            expires_at,
        )
        .map_err(|_| QuoteError::Storage)?;
    if !created {
        return Err(QuoteError::TooMany);
    }
    let address = deposit_address(&chain.factory, &chain.implementation, &salt);
    Ok(Quote {
        invoice: hex::encode(id),
        method,
        chain_id: method.chain_id(),
        token: method.token(),
        symbol: method.symbol(),
        address: hex_addr(&address),
        send_units: send.to_string(),
        send_amount: format!("{}.{:02}", send / 1_000_000, (send % 1_000_000) / 10_000),
        credit_usd: usd(credit),
        conversion_fee_usd: usd(fees.conversion),
        network_fee_usd: usd(fees.network),
        total_fee_usd: usd(send as i64 * 1000 - credit),
        expires_at,
        confirmations: method.confirmations(),
    })
}

// ---------------------------------------------------------------------------
// Surveillance des adresses en attente
// ---------------------------------------------------------------------------

/// Que faire d'un dépôt après lecture du solde de son adresse.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Wait,
    /// Porter le crédit total du dépôt à ce montant (seul l'écart est ajouté).
    Credit(i64),
    /// Délai de grâce écoulé : effacer le lien avec le compte, balayer l'adresse.
    Unlink,
    /// Jamais payé (ou moins que les frais) : oublier le devis.
    Forget,
}

/// Décision pour un dépôt, d'après le solde `received` de son adresse au dernier bloc confirmé.
pub fn decide(inv: &PendingInvoice, received: u128, now: u64) -> Action {
    let expired = now > inv.expires_at;
    let total = if received >= inv.send_units || (received > 0 && expired) {
        credit_for(received, inv.send_units, inv.credit)
    } else {
        0
    };
    if total > inv.credited {
        return Action::Credit(total);
    }
    if inv.paid && now > inv.expires_at + GRACE_SECS {
        return Action::Unlink;
    }
    if !inv.paid && now > inv.expires_at + FORGET_AFTER_SECS {
        // Rien, ou moins que les frais : l'adresse n'est pas balayée (le gas coûterait plus
        // que ce qu'elle contient).
        return Action::Forget;
    }
    Action::Wait
}

/// Un tour : pour chaque chaîne, lit le solde des adresses encore reliées à un compte au dernier
/// bloc confirmé. Les devis expirés ne sont relus qu'un tour sur [`SLOW_EVERY`].
pub async fn watch_once(http: &reqwest::Client, cfg: &Config, ledger: &Ledger, round: u64) {
    let now = unix_now();
    for chain in &cfg.chains {
        let Ok(head) = rpc(http, &chain.rpc, "eth_blockNumber", serde_json::json!([])).await else {
            continue;
        };
        let Some(head) = quantity(&head) else {
            continue;
        };
        let confirmed = (head as u64).saturating_sub(chain.method.confirmations() - 1);
        for inv in ledger.pending_invoices(chain.method.id()) {
            if now > inv.expires_at && !round.is_multiple_of(SLOW_EVERY) {
                continue;
            }
            let address = deposit_address(&chain.factory, &chain.implementation, &inv.salt);
            let Ok(received) =
                balance_of(http, &chain.rpc, chain.method.token(), &address, confirmed).await
            else {
                continue;
            };
            match decide(&inv, received, now) {
                Action::Wait => {}
                Action::Credit(total) => {
                    let _ = ledger.credit_invoice(&inv.id, total);
                }
                Action::Unlink => ledger.unlink_invoice(&inv.id),
                Action::Forget => ledger.forget_invoice(&inv.id),
            }
        }
    }
}

/// Tâche de fond.
pub async fn watch(http: reqwest::Client, cfg: Arc<Config>, ledger: Arc<Ledger>) {
    let mut round = 0u64;
    loop {
        watch_once(&http, &cfg, &ledger, round).await;
        round = round.wrapping_add(1);
        tokio::time::sleep(WATCH_EVERY).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rates() -> Rates {
        Rates {
            conversion_bps: 150,
            across_bps: Some(8),
            // 3000 $ l'ETH.
            eth_usd_nano: 3000 * NANO as u128,
            // 0,04 gwei.
            gas_price_ethereum: 40_000_000,
            gas_price_robinhood: Some(20_000_000),
        }
    }

    #[test]
    fn deposit_address_vector() {
        // Même calcul que MycelDepositFactory.addressOf ; vecteur repris dans le test Solidity.
        let a = deposit_address(&[0x11; 20], &[0x22; 20], &{
            let mut s = [0u8; 32];
            s[30] = 0x0a;
            s[31] = 0xbc;
            s
        });
        assert_eq!(hex_addr(&a), DEPOSIT_ADDRESS_VECTOR);
        assert_eq!(clone_code(&[0x22; 20]).len(), 55);
    }

    /// Vérifié indépendamment avec le keccak d'un nœud Ethereum (`web3_sha3`), et repris dans
    /// `contracts/test/MycelDeposit.t.sol`.
    const DEPOSIT_ADDRESS_VECTOR: &str = "0xd4e5293552fa161181afe657c9f3d3597938f2d2";

    #[test]
    fn fees_and_amount_for_100_dollars() {
        let credit = 100 * NANO;
        let f = fees_for(Method::EthereumUsdc, credit, &rates()).unwrap();
        // 66,67 $ convertis à 1,50 % + 0,25 % = 1,1667 $.
        assert_eq!(f.conversion, 1_166_666_667);
        // 150 000 gas × 0,04 gwei × 3000 $ = 0,018 $.
        assert_eq!(f.network, 18_000_000);
        // 101,181… → 101,19 USDC.
        assert_eq!(send_units(credit, &f), 101_190_000);
        // L'USDG ajoute Across.
        let g = fees_for(Method::RobinhoodUsdg, credit, &rates()).unwrap();
        assert!(g.conversion > f.conversion);
    }

    #[test]
    fn credit_is_proportional_or_net_of_fees() {
        let credit = 100 * NANO;
        let send = 101_190_000;
        assert_eq!(credit_for(send, send, credit), credit);
        // Paie le double : crédité du double.
        assert_eq!(credit_for(2 * send, send, credit), 2 * credit);
        // Paie 50 USDC : 50 $ moins 1,19 $ de frais.
        assert_eq!(credit_for(50_000_000, send, credit), 48_810_000_000);
        // Paie moins que les frais : rien.
        assert_eq!(credit_for(1_000_000, send, credit), 0);
    }

    /// Sur le réseau : frais réels du moment pour 20, 100 et 1000 $ de crédit.
    /// `cargo test -p mycel-gateway -- --ignored real_quote --nocapture`
    #[tokio::test]
    #[ignore]
    async fn real_quote_fees() {
        let http = reqwest::Client::new();
        let cfg = Config {
            chains: Vec::new(),
            rpc_ethereum: Method::EthereumUsdc.default_rpc().into(),
        };
        let r = RateCache::default().get(&http, &cfg).await.unwrap();
        println!(
            "TAO Intents {} pb, Across {:?} pb, ETH {:.2} $, gas Ethereum {:.3} gwei, Robinhood {:?} wei",
            r.conversion_bps,
            r.across_bps,
            r.eth_usd_nano as f64 / 1e9,
            r.gas_price_ethereum as f64 / 1e9,
            r.gas_price_robinhood
        );
        for m in Method::ALL {
            for usd in [20, 100, 1000] {
                let credit = usd * NANO;
                let f = fees_for(m, credit, &r).unwrap();
                let send = send_units(credit, &f);
                println!(
                    "{:<15} {usd:>5} $ de crédit : envoyer {:.2} {} (conversion {:.2} $, réseau {:.4} $)",
                    m.id(),
                    send as f64 / 1e6,
                    m.symbol(),
                    f.conversion as f64 / 1e9,
                    f.network as f64 / 1e9
                );
            }
        }
    }

    #[test]
    fn methods_round_trip() {
        for m in Method::ALL {
            assert_eq!(Method::parse(m.id()), Some(m));
        }
        assert_eq!(Method::parse("base:usdc"), None);
    }

    fn inv(credited: i64, paid: bool) -> PendingInvoice {
        PendingInvoice {
            id: [0; 16],
            salt: [0; 32],
            send_units: 101_000_000,
            credit: 100 * NANO,
            expires_at: 1_000,
            credited,
            paid,
        }
    }

    #[test]
    fn decisions_over_the_life_of_a_deposit() {
        // Rien reçu, devis valable : attendre.
        assert_eq!(decide(&inv(0, false), 0, 500), Action::Wait);
        // Paiement partiel avant l'expiration : attendre le reste.
        assert_eq!(decide(&inv(0, false), 50_000_000, 500), Action::Wait);
        // Paiement complet : crédit.
        assert_eq!(
            decide(&inv(0, false), 101_000_000, 500),
            Action::Credit(100 * NANO)
        );
        // Déjà crédité, rien de nouveau : attendre la fin du délai de grâce.
        assert_eq!(
            decide(&inv(100 * NANO, true), 101_000_000, 2_000),
            Action::Wait
        );
        // Complément pendant le délai de grâce : nouveau total, au prorata.
        assert_eq!(
            decide(&inv(100 * NANO, true), 202_000_000, 2_000),
            Action::Credit(200 * NANO)
        );
        // Délai écoulé : effacer le lien, balayer.
        let late = 1_000 + GRACE_SECS + 1;
        assert_eq!(
            decide(&inv(100 * NANO, true), 101_000_000, late),
            Action::Unlink
        );
        // Partiel puis expiré : crédit de ce qui est arrivé moins les frais.
        assert_eq!(
            decide(&inv(0, false), 51_000_000, 1_001),
            Action::Credit(50 * NANO)
        );
        // Moins que les frais : rien à créditer, oublié plus tard, jamais balayé.
        assert_eq!(decide(&inv(0, false), 500_000, 1_001), Action::Wait);
        let forget = 1_000 + FORGET_AFTER_SECS + 1;
        assert_eq!(decide(&inv(0, false), 500_000, forget), Action::Forget);
        assert_eq!(decide(&inv(0, false), 0, forget), Action::Forget);
    }

    #[test]
    fn absurd_rates_are_refused() {
        assert_eq!(sane_bps(40), Ok(40));
        assert!(sane_bps(-5).is_err());
        assert!(sane_bps(MAX_RATE_BPS + 1).is_err());
    }
}
