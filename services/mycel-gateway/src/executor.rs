//! Exécuteur de trésorerie : il fait circuler l'argent des dépôts, sans intervention.
//!
//! Toutes les 5 minutes :
//! 1. **Balayage** : les adresses de dépôt déjà créditées envoient leurs fonds au portefeuille
//!    chaud (le collecteur des fabriques).
//! 2. **TAO → Chutes** : le TAO reçu sur le portefeuille chaud, côté Bittensor EVM, est envoyé à
//!    l'adresse de paiement du compte Chutes (lue dans l'API Chutes à chaque fois), par le
//!    transfert officiel de Bittensor (précompilé `0x800`). On garde ainsi notre propre historique.
//!    Avec `MYCEL_TAO_WALLET` (adresse SS58 d'un portefeuille Bittensor à soi), le TAO part là à
//!    la place, et Chutes est payé à la main depuis ce portefeuille : les fonds restent sous
//!    contrôle si quelque chose cloche chez Chutes.
//! 3. **Conversion** : quand assez de part Chutes est due (compteur `to_convert`), ou que le solde
//!    Chutes baisse, un lot d'USDC Ethereum est converti en TAO, livré au portefeuille chaud sur
//!    Bittensor EVM. Deux routes : TAO Intents, et ChangeNOW en secours (avec `CHANGENOW_API_KEY`,
//!    livré à l'adresse SS58 miroir du portefeuille chaud). On prend celle qui livre le plus de
//!    TAO sous le plafond de coût, ou celle qui répond. S'il manque de l'USDC, l'USDG de Robinhood
//!    Chain est d'abord ramené en USDC sur Ethereum par Across.
//! 4. **Marge** : ce qui dépasse les besoins (part Chutes due, réserve pour les gros modèles,
//!    fonds de roulement) part à la trésorerie froide, dont aucune clé n'est sur le serveur.
//!
//! Chaque opération est inscrite dans `treasury_log` avec le hash de sa transaction. En mode
//! simulation (`MYCEL_EXECUTOR_DRY_RUN=1`), tout est calculé et inscrit, mais rien n'est envoyé.

// Les fonctions générées par `sol!` reprennent les paramètres des contrats (Across en a 12).
#![allow(clippy::too_many_arguments)]

use std::sync::Arc;
use std::time::Duration;

use alloy::network::EthereumWallet;
use alloy::primitives::{Address, B256, Bytes, U256, address};
use alloy::providers::{Provider, ProviderBuilder};
use alloy::signers::local::PrivateKeySigner;
use alloy::sol;
use alloy::sol_types::SolValue;
use blake2::Digest;

use crate::billing::{Ledger, NANO, TO_CONVERT};
use crate::invoices::{self, Method};

sol! {
    #[sol(rpc)]
    interface IERC20 {
        function balanceOf(address owner) external view returns (uint256);
        function transfer(address to, uint256 amount) external returns (bool);
        function approve(address spender, uint256 amount) external returns (bool);
        function allowance(address owner, address spender) external view returns (uint256);
    }

    #[sol(rpc)]
    interface IDepositFactory {
        function sweepMany(bytes32[] calldata salts, address token) external returns (uint256);
        function implementation() external view returns (address);
    }

    #[sol(rpc)]
    interface IAutoRefill {
        function operator() external view returns (address);
        function factory() external view returns (address);
        function rules(address user) external view returns (address token, uint64 period, uint64 minInterval, uint128 maxPerPull, uint128 periodCap, uint64 periodStart, uint64 lastPull, uint128 spentInPeriod);
        function available(address user) external view returns (uint256);
        function nextSalt(address user) external view returns (bytes32);
        function pull(address user, uint256 amount) external;
    }

    #[sol(rpc)]
    interface IDepositWallet {
        function collector() external view returns (address);
    }

    /// Précompilé de transfert de Bittensor EVM : envoie `msg.value` à une clé Substrate.
    #[sol(rpc)]
    interface IBalanceTransfer {
        function transfer(bytes32 data) external payable;
    }

    #[sol(rpc)]
    interface ISettler {
        struct OnchainCrossChainOrder { uint32 fillDeadline; bytes32 orderDataType; bytes orderData; }
        function open(OnchainCrossChainOrder order) external payable;
        function protocolFeeBps() external view returns (uint16);
        function paused() external view returns (bool);
        function ONCHAIN_ORDER_DATA_TYPEHASH() external view returns (bytes32);
    }

    #[sol(rpc)]
    interface ISpokePool {
        function depositV3(
            address depositor, address recipient, address inputToken, address outputToken,
            uint256 inputAmount, uint256 outputAmount, uint256 destinationChainId,
            address exclusiveRelayer, uint32 quoteTimestamp, uint32 fillDeadline,
            uint32 exclusivityDeadline, bytes message
        ) external payable;
    }

    /// Données d'ordre TAO Intents (format `9737`, avec adresse de remboursement).
    struct OrderData9737 {
        address user;
        address inputTokenToSwapFrom;
        uint24 poolFee;
        uint256 inputAmountToSwapFrom;
        uint32 swapDeadline;
        address inputToken;
        uint256 inputAmount;
        address outputToken;
        uint256 outputAmount;
        uint256 destinationChainId;
        bytes32 recipient;
        uint16 maxProtocolFeeBps;
        bytes subtensorData;
        address refundTo;
    }
}

const USDC_ETHEREUM: Address = address!("A0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48");
const USDG_ROBINHOOD: Address = address!("5fc5360D0400a0Fd4f2af552ADD042D716F1d168");
const NATIVE: Address = address!("EeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE");
const BALANCE_TRANSFER: Address = address!("0000000000000000000000000000000000000800");
/// Format d'ordre connu ; un autre format (contrat migré) arrête la conversion.
const TYPEHASH_9737: B256 =
    alloy::primitives::b256!("9737b0b362a744b403d9e7aec36e74569a858b0731f589837af18740ee3a3df3");
/// Contrats TAO Intents acceptés sur Ethereum (celui que nomme le devis doit en faire partie).
const KNOWN_SETTLERS: &[Address] = &[address!("1252456515616DE1cFF3bc0a15CCF3b85Bf9294B")];
/// Contrat Across de Robinhood Chain.
const ACROSS_SPOKE_ROBINHOOD: Address = address!("D29C85F15DF544bA632C9E25829fd29d767d7978");
const RPC_SUBTENSOR: &str = "https://lite.chain.opentensor.ai";
const CHUTES_API: &str = "https://api.chutes.ai";

/// Réponse des commandes admin quand un tour de l'exécuteur est en cours.
const BUSY: &str = "un tour de l'exécuteur est en cours, réessayer dans quelques minutes";

pub const EVERY: Duration = Duration::from_secs(5 * 60);
/// Taille des lots de conversion, en dollars.
pub const BATCH_MIN_USD: i64 = 500;
pub const BATCH_MAX_USD: i64 = 2000;
/// Sous ce solde Chutes, on convertit même un petit lot.
pub const CHUTES_LOW_USD: f64 = 25.0;
/// Plus petit lot possible (minimum TAO Intents : 10 $).
pub const URGENT_MIN_USD: i64 = 20;
/// Plus petite conversion forcée à la main (minimum TAO Intents, avec une marge).
pub const FORCE_MIN_USD: i64 = 11;
/// Coût de conversion maximal accepté, en points de base.
pub const MAX_CONVERSION_BPS: i64 = 300;
/// Plafond qu'une conversion forcée (admin) peut demander, pour les petits montants où les
/// frais fixes du solveur pèsent lourd.
pub const MAX_FORCED_CONVERSION_BPS: i64 = 1000;
pub const MAX_PROTOCOL_FEE_BPS: u16 = 50;
/// Une conversion dont le TAO n'est pas arrivé dans ce délai est jugée remboursée (12 h : les
/// échanges ChangeNOW en vérification peuvent être lents). Si le TAO arrive quand même après,
/// Chutes est simplement payé d'avance.
pub const CONVERSION_TIMEOUT_SECS: u64 = 12 * 3600;
/// Fonds de roulement gardés sur le portefeuille chaud, en dollars.
pub const FLOAT_USD: i64 = 10;
/// Envoi minimal vers la trésorerie froide, en dollars.
pub const MIN_FORWARD_USD: i64 = 10;
/// TAO gardé sur Bittensor EVM pour le gas (0,0005 TAO, en wei, environ 0,10 $). Un envoi à
/// Chutes coûte environ 28 700 de gas à 5 gwei, soit 0,00014 TAO (mesuré le 29 nov. 2026) : la
/// réserve en couvre trois. Tout le reste part chez Chutes.
pub const TAO_GAS_RESERVE_WEI: u128 = 500_000_000_000_000;
/// Envoi minimal vers Chutes (0,002 TAO, environ 0,40 $ : le gas en coûte moins de 10 %).
pub const MIN_TAO_FORWARD_WEI: u128 = 2_000_000_000_000_000;

pub struct Config {
    signer: PrivateKeySigner,
    pub hot: Address,
    pub cold: Address,
    pub dry_run: bool,
    /// Portefeuille TAO à soi (SS58) : s'il est donné, le TAO y va au lieu d'aller à Chutes.
    pub tao_wallet: Option<String>,
    chutes_api_key: String,
    rpc_ethereum: String,
    rpc_robinhood: String,
    rpc_subtensor: String,
    /// Clé ChangeNOW (`CHANGENOW_API_KEY`) : active la route de conversion de secours.
    changenow_key: Option<String>,
    /// Adresse SS58 miroir du portefeuille chaud : ce qui y arrive apparaît côté EVM.
    pub hot_ss58: String,
    /// Contrat `MycelAutoRefill` sur Ethereum (`MYCEL_AUTOREFILL_ETHEREUM`) : recharge
    /// automatique facultative, dont le portefeuille chaud est l'opérateur.
    pub autorefill: Option<Address>,
}

impl Config {
    /// `MYCEL_HOT_WALLET_KEY` et `MYCEL_COLD_TREASURY` ; sans eux, l'exécuteur ne tourne pas.
    pub fn from_env(chutes_api_key: &str) -> Result<Option<Self>, String> {
        let (Some(key), Some(cold)) = (
            crate::env_set("MYCEL_HOT_WALLET_KEY"),
            crate::env_set("MYCEL_COLD_TREASURY"),
        ) else {
            return Ok(None);
        };
        let signer: PrivateKeySigner = key
            .trim()
            .trim_start_matches("0x")
            .parse()
            .map_err(|_| "MYCEL_HOT_WALLET_KEY : clé privée invalide".to_string())?;
        let cold: Address = cold
            .trim()
            .parse()
            .map_err(|_| "MYCEL_COLD_TREASURY : adresse 0x… attendue".to_string())?;
        let hot = signer.address();
        if cold == hot || cold == Address::ZERO {
            return Err("MYCEL_COLD_TREASURY doit être une autre adresse".into());
        }
        let tao_wallet = match std::env::var("MYCEL_TAO_WALLET") {
            Ok(a) if !a.trim().is_empty() => {
                let a = a.trim().to_string();
                if ss58_pubkey(&a).is_none() {
                    return Err("MYCEL_TAO_WALLET : adresse SS58 (5…) attendue".into());
                }
                Some(a)
            }
            _ => None,
        };
        let var = |k: &str, d: &str| crate::env_set(k).unwrap_or_else(|| d.into());
        Ok(Some(Self {
            signer,
            hot,
            cold,
            dry_run: std::env::var("MYCEL_EXECUTOR_DRY_RUN").is_ok_and(|v| v == "1"),
            tao_wallet,
            chutes_api_key: chutes_api_key.to_string(),
            rpc_ethereum: var("MYCEL_RPC_ETHEREUM", "https://ethereum-rpc.publicnode.com"),
            rpc_robinhood: var(
                "MYCEL_RPC_ROBINHOOD",
                "https://rpc.mainnet.chain.robinhood.com",
            ),
            rpc_subtensor: var("MYCEL_RPC_SUBTENSOR", RPC_SUBTENSOR),
            changenow_key: std::env::var("CHANGENOW_API_KEY")
                .ok()
                .map(|k| k.trim().to_string())
                .filter(|k| !k.is_empty()),
            hot_ss58: evm_mirror_ss58(hot),
            autorefill: crate::env_set("MYCEL_AUTOREFILL_ETHEREUM")
                .map(|a| {
                    a.parse()
                        .map_err(|_| "MYCEL_AUTOREFILL_ETHEREUM : adresse invalide".to_string())
                })
                .transpose()?,
        }))
    }

    fn wallet(&self) -> EthereumWallet {
        EthereumWallet::from(self.signer.clone())
    }

    fn rpc_of(&self, m: Method) -> &str {
        match m {
            Method::EthereumUsdc => &self.rpc_ethereum,
            Method::RobinhoodUsdg => &self.rpc_robinhood,
        }
    }
}

type R<T> = Result<T, String>;

fn e(ctx: &str) -> impl Fn(String) -> String + '_ {
    move |m| format!("{ctx} : {m}")
}

fn s<E: std::fmt::Display>(x: E) -> String {
    x.to_string()
}

/// Clé publique (32 octets) d'une adresse SS58, somme de contrôle vérifiée.
pub fn ss58_pubkey(address: &str) -> Option<[u8; 32]> {
    let raw = bs58::decode(address).into_vec().ok()?;
    // Préfixe d'un octet (réseaux 0 à 63), clé de 32 octets, somme de contrôle de 2 octets.
    if raw.len() != 35 || raw[0] >= 64 {
        return None;
    }
    let mut h = blake2::Blake2b512::new();
    h.update(b"SS58PRE");
    h.update(&raw[..33]);
    let sum = h.finalize();
    if sum[..2] != raw[33..] {
        return None;
    }
    raw[1..33].try_into().ok()
}

/// Adresse SS58 (préfixe 42) d'une clé publique, avec sa somme de contrôle.
fn ss58_encode(pubkey: &[u8; 32]) -> String {
    let mut raw = vec![42u8];
    raw.extend_from_slice(pubkey);
    let mut h = blake2::Blake2b512::new();
    h.update(b"SS58PRE");
    h.update(&raw);
    let sum = h.finalize();
    raw.extend_from_slice(&sum[..2]);
    bs58::encode(raw).into_string()
}

/// Compte Substrate qui porte le solde d'une adresse EVM sur Bittensor :
/// `blake2_256("evm:" ‖ adresse)`. Du TAO natif envoyé là se retrouve sur l'adresse EVM.
pub fn evm_mirror_ss58(evm: Address) -> String {
    let mut h = blake2::Blake2b::<blake2::digest::consts::U32>::new();
    h.update(b"evm:");
    h.update(evm.as_slice());
    let pubkey: [u8; 32] = h.finalize().into();
    ss58_encode(&pubkey)
}

/// Devis TAO Intents (USDC Ethereum → TAO natif sur Bittensor EVM).
struct IntentsQuote {
    settler: Address,
    output: U256,
    rate_bps: i64,
    fill_deadline: u32,
}

/// Estimation ChangeNOW (USDC Ethereum → TAO natif, livré à l'adresse SS58 miroir).
struct ChangeNowQuote {
    output: U256,
    rate_bps: i64,
    /// Taux fixe garanti, si ChangeNOW en propose un pour cette clé ; sinon taux flottant.
    rate_id: Option<String>,
}

enum Route {
    Intents(IntentsQuote),
    ChangeNow(ChangeNowQuote),
}

impl Route {
    fn output(&self) -> U256 {
        match self {
            Self::Intents(q) => q.output,
            Self::ChangeNow(q) => q.output,
        }
    }

    fn rate_bps(&self) -> i64 {
        match self {
            Self::Intents(q) => q.rate_bps,
            Self::ChangeNow(q) => q.rate_bps,
        }
    }

    fn name(&self) -> &'static str {
        match self {
            Self::Intents(_) => "TAO Intents",
            Self::ChangeNow(_) => "ChangeNOW",
        }
    }
}

/// Montant de TAO (« 0.5395 » ou nombre JSON) → wei (18 décimales).
fn tao_wei(v: &serde_json::Value) -> Option<U256> {
    let s = match v {
        serde_json::Value::Number(n) => format!("{:.9}", n.as_f64()?),
        serde_json::Value::String(s) => s.clone(),
        _ => return None,
    };
    crate::swaps::parse_units(&s, 18).map(U256::from)
}

/// Coût d'une conversion en points de base : écart entre le TAO livré et ce que vaudrait
/// `usd_nano` au prix de marché (`market_wei` TAO pour ce montant).
fn cost_bps(output: U256, market_wei: f64) -> i64 {
    if market_wei <= 0.0 {
        return i64::MAX;
    }
    ((1.0 - output.saturating_to::<u128>() as f64 / market_wei) * 10_000.0).round() as i64
}

/// Choisit la route qui livre le plus de TAO parmi celles dont le coût est acceptable.
fn pick_route(routes: Vec<Route>, max_bps: i64, errors: &mut Vec<String>) -> Option<Route> {
    let mut best: Option<Route> = None;
    for r in routes {
        if r.rate_bps() > max_bps {
            errors.push(format!(
                "{} : coût trop élevé ({} pb)",
                r.name(),
                r.rate_bps()
            ));
            continue;
        }
        if best.as_ref().is_none_or(|b| r.output() > b.output()) {
            best = Some(r);
        }
    }
    best
}

/// Wei → gwei, pour les compteurs SQLite (entiers 64 bits).
fn gwei(wei: U256) -> i64 {
    i64::try_from(wei / U256::from(1_000_000_000u64)).unwrap_or(i64::MAX)
}

/// Dollars (nano) → unités d'un stablecoin à 6 décimales.
fn units(nano: i64) -> U256 {
    U256::from((nano.max(0) / 1000) as u64)
}

fn nano(units: U256) -> i64 {
    i64::try_from(units.saturating_to::<u128>().saturating_mul(1000)).unwrap_or(i64::MAX)
}

fn usd_str(nano: i64) -> String {
    format!("{:.2} $", nano as f64 / NANO as f64)
}

/// Décide la taille du lot à convertir (nano-dollars), ou 0.
pub fn batch_size(to_convert: i64, chutes_balance_usd: Option<f64>) -> i64 {
    let urgent = chutes_balance_usd.is_some_and(|b| b < CHUTES_LOW_USD);
    let min = if urgent {
        URGENT_MIN_USD
    } else {
        BATCH_MIN_USD
    } * NANO;
    if to_convert < min {
        return 0;
    }
    to_convert.min(BATCH_MAX_USD * NANO)
}

/// Ce qui doit rester sur le portefeuille chaud : la part Chutes due, la réserve pour le
/// complément des gros modèles (1/6 des soldes non dépensés), et le fonds de roulement.
pub fn keep_on_hot(to_convert: i64, user_balances: i64) -> i64 {
    to_convert.max(0) + user_balances.max(0) / 6 + FLOAT_USD * NANO
}

struct Chutes {
    payment_ss58: String,
    balance_usd: Option<f64>,
}

async fn chutes_me(http: &reqwest::Client, key: &str) -> R<Chutes> {
    let v: serde_json::Value = http
        .get(format!("{CHUTES_API}/users/me"))
        .bearer_auth(key)
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(s)?
        .error_for_status()
        .map_err(s)?
        .json()
        .await
        .map_err(s)?;
    Ok(Chutes {
        payment_ss58: v["payment_address"]
            .as_str()
            .ok_or("payment_address absent")?
            .to_string(),
        balance_usd: v["balance"].as_f64(),
    })
}

pub struct Executor {
    pub cfg: Config,
    pub deposits: Option<Arc<invoices::Config>>,
    pub ledger: Arc<Ledger>,
    pub http: reqwest::Client,
    /// Une seule opération à la fois (tour automatique ou conversion forcée) : deux envois
    /// simultanés du même portefeuille se disputeraient le nonce et les fonds.
    pub busy: tokio::sync::Mutex<()>,
}

impl Executor {
    fn log(&self, kind: &str, chain: &str, amount: &str, tx: Option<&str>, note: &str) {
        let note = if self.cfg.dry_run && tx.is_none() {
            format!("simulation : {note}")
        } else {
            note.to_string()
        };
        self.ledger.log_treasury(kind, chain, amount, tx, &note);
    }

    /// Vérifie au démarrage que les fabriques envoient bien au portefeuille chaud.
    pub async fn check(&self) -> R<()> {
        let Some(deps) = &self.deposits else {
            return Ok(());
        };
        for c in &deps.chains {
            let p = ProviderBuilder::new().connect_http(c.rpc.parse().map_err(s)?);
            let w = IDepositWallet::new(Address::from(c.implementation), &p);
            let collector = w.collector().call().await.map_err(s)?;
            if collector != self.cfg.hot {
                return Err(format!(
                    "la fabrique {} envoie à {collector}, pas au portefeuille chaud {}",
                    c.method.id(),
                    self.cfg.hot
                ));
            }
        }
        // Le contrat de recharge automatique doit prélever pour le portefeuille chaud, vers la
        // fabrique Ethereum : sinon les prélèvements arriveraient où on ne les voit pas.
        if let Some(contract) = self.cfg.autorefill {
            let eth = deps
                .chains
                .iter()
                .find(|c| c.method == Method::EthereumUsdc)
                .ok_or("recharge automatique : pas de fabrique Ethereum")?;
            let p = ProviderBuilder::new().connect_http(eth.rpc.parse().map_err(s)?);
            let c = IAutoRefill::new(contract, &p);
            let (operator, factory) = (
                c.operator().call().await.map_err(s)?,
                c.factory().call().await.map_err(s)?,
            );
            if operator != self.cfg.hot || factory != Address::from(eth.factory) {
                return Err(format!(
                    "recharge automatique : opérateur {operator} et fabrique {factory} inattendus"
                ));
            }
        }
        Ok(())
    }

    pub async fn tick(&self) {
        let _busy = self.busy.lock().await;
        if let Err(m) = self.sweep().await {
            self.log("error", "-", "-", None, &m);
        }
        let chutes = chutes_me(&self.http, &self.cfg.chutes_api_key).await;
        match &chutes {
            Ok(c) => {
                let to = self.cfg.tao_wallet.as_deref().unwrap_or(&c.payment_ss58);
                if let Err(m) = self.forward_tao(to).await {
                    self.log("error", "bittensor", "-", None, &m);
                }
                // Délais dépassés, même sans TAO arrivé à ce tour.
                self.settle_conversions(0);
                if let Err(m) = self.convert(c.balance_usd).await {
                    self.log("error", "ethereum", "-", None, &m);
                }
            }
            Err(m) => self.log("error", "chutes", "-", None, &format!("API Chutes : {m}")),
        }
        if let Err(m) = self.forward_margin().await {
            self.log("error", "-", "-", None, &m);
        }
    }

    /// 1. Balayage des adresses de dépôt créditées.
    async fn sweep(&self) -> R<()> {
        let Some(deps) = &self.deposits else {
            return Ok(());
        };
        for c in &deps.chains {
            let todo = self.ledger.credited_invoices(c.method.id());
            if todo.is_empty() {
                continue;
            }
            let salts: Vec<B256> = todo.iter().map(|(_, s)| B256::from(*s)).collect();
            let token: Address = c.method.token().parse().map_err(s)?;
            let note = format!("{} adresse(s)", salts.len());
            if self.cfg.dry_run {
                self.log("sweep", c.method.id(), "-", None, &note);
                continue;
            }
            let p = ProviderBuilder::new()
                .wallet(self.cfg.wallet())
                .connect_http(c.rpc.parse().map_err(s)?);
            let f = IDepositFactory::new(Address::from(c.factory), &p);
            let receipt = f
                .sweepMany(salts, token)
                .send()
                .await
                .map_err(s)
                .map_err(e("balayage"))?
                .with_timeout(Some(Duration::from_secs(600)))
                .get_receipt()
                .await
                .map_err(s)?;
            if !receipt.status() {
                return Err("balayage : transaction échouée".into());
            }
            for (id, _) in &todo {
                self.ledger.forget_swept(id);
            }
            self.log(
                "sweep",
                c.method.id(),
                "-",
                Some(&format!("{:#x}", receipt.transaction_hash)),
                &note,
            );
        }
        Ok(())
    }

    /// 2. TAO du portefeuille chaud (Bittensor EVM) → adresse de paiement Chutes.
    async fn forward_tao(&self, to_ss58: &str) -> R<()> {
        let pubkey = ss58_pubkey(to_ss58).ok_or("adresse SS58 de destination illisible")?;
        let (kind, what) = if self.cfg.tao_wallet.is_some() {
            ("tao_to_wallet", "envoi au portefeuille TAO")
        } else {
            ("tao_to_chutes", "envoi à Chutes")
        };
        let p = ProviderBuilder::new()
            .wallet(self.cfg.wallet())
            .connect_http(self.cfg.rpc_subtensor.parse().map_err(s)?);
        let balance = p.get_balance(self.cfg.hot).await.map_err(s)?;
        let amount = balance.saturating_sub(U256::from(TAO_GAS_RESERVE_WEI));
        if amount < U256::from(MIN_TAO_FORWARD_WEI) {
            return Ok(());
        }
        let shown = format!("{:.4} TAO", amount.saturating_to::<u128>() as f64 / 1e18);
        if self.cfg.dry_run {
            self.log(kind, "bittensor", &shown, None, to_ss58);
            return Ok(());
        }
        let bt = IBalanceTransfer::new(BALANCE_TRANSFER, &p);
        let receipt = bt
            .transfer(B256::from(pubkey))
            .value(amount)
            .send()
            .await
            .map_err(s)
            .map_err(e(what))?
            .with_timeout(Some(Duration::from_secs(300)))
            .get_receipt()
            .await
            .map_err(s)?;
        if !receipt.status() {
            return Err(format!("{what} : transaction échouée"));
        }
        self.log(
            kind,
            "bittensor",
            &shown,
            Some(&format!("{:#x}", receipt.transaction_hash)),
            to_ss58,
        );
        self.settle_conversions(gwei(amount));
        Ok(())
    }

    /// Rapproche le TAO arrivé des conversions en cours ; une conversion jamais livrée remet sa
    /// part Chutes à convertir (l'USDC remboursé est sur le portefeuille chaud).
    fn settle_conversions(&self, arrived_gwei: i64) {
        match self.ledger.settle_conversions(
            arrived_gwei,
            invoices::unix_now(),
            CONVERSION_TIMEOUT_SECS,
        ) {
            Ok(restored) => {
                for (route, amount) in restored {
                    let note =
                        format!("conversion {route} non livrée : part Chutes remise à convertir");
                    self.log("error", "ethereum", &usd_str(amount), None, &note);
                }
            }
            Err(m) => self.log("error", "-", "-", None, &format!("rapprochement : {m}")),
        }
    }

    async fn stable_balance(&self, m: Method) -> R<U256> {
        let p = ProviderBuilder::new().connect_http(self.cfg.rpc_of(m).parse().map_err(s)?);
        let token: Address = m.token().parse().map_err(s)?;
        IERC20::new(token, &p)
            .balanceOf(self.cfg.hot)
            .call()
            .await
            .map_err(s)
    }

    /// 3. Conversion d'un lot de part Chutes en TAO.
    async fn convert(&self, chutes_balance_usd: Option<f64>) -> R<()> {
        let batch = batch_size(self.ledger.counter(TO_CONVERT), chutes_balance_usd);
        if batch == 0 {
            return Ok(());
        }
        let usdc = self.stable_balance(Method::EthereumUsdc).await?;
        if nano(usdc) < batch {
            // Pas assez d'USDC sur Ethereum : on ramène de l'USDG, au prochain tour on convertit.
            let usdg = self.stable_balance(Method::RobinhoodUsdg).await?;
            let missing = batch - nano(usdc);
            // 2 % de plus que le manque : le pont garde jusqu'à 1 % de frais, sinon il resterait
            // un écart trop petit pour être ponté et la conversion n'aurait jamais lieu.
            let bridge = (missing.saturating_mul(102) / 100).min(nano(usdg));
            if bridge >= URGENT_MIN_USD * NANO {
                return self.bridge_usdg(bridge).await;
            }
            // Écart de la taille des frais : on convertit l'USDC disponible.
            if nano(usdc) >= URGENT_MIN_USD * NANO {
                return self
                    .convert_to_tao(nano(usdc), MAX_CONVERSION_BPS)
                    .await
                    .map(|_| ());
            }
            return Err(format!(
                "pas assez de fonds pour convertir {} (USDC {}, USDG {})",
                usd_str(batch),
                usd_str(nano(usdc)),
                usd_str(nano(usdg))
            ));
        }
        self.convert_to_tao(batch, MAX_CONVERSION_BPS)
            .await
            .map(|_| ())
    }

    /// Conversion forcée (admin) : convertit tout de suite `usd` dollars d'USDC Ethereum en TAO,
    /// sans attendre un lot. Par défaut, la part Chutes due, et au moins le minimum de TAO
    /// Intents. Sert aux tests et au pilotage à la main.
    pub async fn convert_now(&self, usd: Option<f64>, max_bps: Option<i64>) -> R<String> {
        let max_bps = max_bps
            .unwrap_or(MAX_CONVERSION_BPS)
            .clamp(0, MAX_FORCED_CONVERSION_BPS);
        let _busy = self.busy.try_lock().map_err(|_| BUSY.to_string())?;
        let due = self.ledger.counter(TO_CONVERT);
        let want = match usd {
            Some(u) if u.is_finite() && u > 0.0 => {
                (u.min(BATCH_MAX_USD as f64) * 100.0).round() as i64 * (NANO / 100)
            }
            Some(_) => return Err("invalid amount".into()),
            None => due,
        }
        .clamp(FORCE_MIN_USD * NANO, BATCH_MAX_USD * NANO);
        let usdc = nano(self.stable_balance(Method::EthereumUsdc).await?);
        if usdc < want {
            // Pas assez d'USDC : on ramène d'abord l'USDG de Robinhood Chain par Across (2 %
            // de plus pour couvrir les frais du pont), puis il faudra relancer la conversion.
            let usdg = nano(self.stable_balance(Method::RobinhoodUsdg).await?);
            let missing = (want - usdc) * 102 / 100;
            let bridge = missing.min(usdg);
            if usdc + bridge < want {
                return Err(format!(
                    "pas assez de fonds sur le portefeuille chaud pour {} (USDC {}, USDG {})",
                    usd_str(want),
                    usd_str(usdc),
                    usd_str(usdg)
                ));
            }
            self.bridge_usdg(bridge).await?;
            return Ok(format!(
                "pont lancé : {} d'USDG vers l'USDC Ethereum (Across, quelques minutes) ; \
                 relancer ensuite la conversion",
                usd_str(bridge)
            ));
        }
        let route = self.convert_to_tao(want, max_bps).await?;
        Ok(format!("{} convertis en TAO ({route})", usd_str(want)))
    }

    /// Balayage forcé (admin) : termine le délai de grâce des dépôts dont le devis a expiré,
    /// puis balaie tout de suite au lieu d'attendre 24 h.
    /// Recharge automatique, étape 1 : la règle du wallet sur le contrat. Renvoie le sel de la
    /// prochaine adresse de dépôt et le montant qu'on peut prélever maintenant (unités USDC).
    /// Erreur si le wallet n'a pas de règle en USDC Ethereum.
    pub async fn autorefill_state(&self, user: Address) -> R<([u8; 32], U256)> {
        let contract = self
            .cfg
            .autorefill
            .ok_or("automatic refill not configured")?;
        let p = ProviderBuilder::new().connect_http(self.cfg.rpc_ethereum.parse().map_err(s)?);
        let c = IAutoRefill::new(contract, &p);
        let rule = c.rules(user).call().await.map_err(s)?;
        if rule.token != USDC_ETHEREUM {
            return Err("no USDC auto-refill rule on Ethereum for this wallet".into());
        }
        let available = c.available(user).call().await.map_err(s)?;
        let salt = c.nextSalt(user).call().await.map_err(s)?;
        Ok((salt.0, available))
    }

    /// Recharge automatique, étape 2 : prélève `amount` (unités USDC) vers l'adresse de dépôt du
    /// sel lu juste avant. Le verrou de l'exécuteur doit être tenu entre les deux étapes : seul
    /// l'opérateur fait avancer le sel.
    pub async fn autorefill_pull(&self, user: Address, amount: U256) -> R<String> {
        let contract = self
            .cfg
            .autorefill
            .ok_or("automatic refill not configured")?;
        if self.cfg.dry_run {
            return Err("executor in dry-run mode: automatic refill unavailable".into());
        }
        let p = ProviderBuilder::new()
            .wallet(self.cfg.wallet())
            .connect_http(self.cfg.rpc_ethereum.parse().map_err(s)?);
        let receipt = IAutoRefill::new(contract, &p)
            .pull(user, amount)
            .send()
            .await
            .map_err(s)
            .map_err(e("recharge automatique"))?
            .with_timeout(Some(Duration::from_secs(300)))
            .get_receipt()
            .await
            .map_err(s)?;
        if !receipt.status() {
            return Err("automatic refill: transaction failed".into());
        }
        let tx = format!("{:#x}", receipt.transaction_hash);
        self.log(
            "autorefill",
            "ethereum:usdc",
            &usd_str(nano(amount)),
            Some(&tx),
            "prélèvement d'une recharge automatique",
        );
        Ok(tx)
    }

    pub async fn sweep_now(&self) -> R<usize> {
        let _busy = self.busy.try_lock().map_err(|_| BUSY.to_string())?;
        let n = self.ledger.end_grace(invoices::unix_now());
        self.sweep().await?;
        Ok(n)
    }

    async fn bridge_usdg(&self, amount: i64) -> R<()> {
        let input = units(amount);
        let url = format!(
            "https://app.across.to/api/suggested-fees?inputToken={USDG_ROBINHOOD}\
             &outputToken={USDC_ETHEREUM}&originChainId=4663&destinationChainId=1\
             &amount={input}&depositor={hot}&recipient={hot}",
            hot = self.cfg.hot
        );
        let q: serde_json::Value = self
            .http
            .get(url)
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .map_err(s)?
            .error_for_status()
            .map_err(s)?
            .json()
            .await
            .map_err(s)?;
        let spoke: Address = q["spokePoolAddress"]
            .as_str()
            .and_then(|a| a.parse().ok())
            .ok_or("Across : spokePoolAddress absent")?;
        if spoke != ACROSS_SPOKE_ROBINHOOD {
            return Err(format!("Across : contrat inattendu {spoke}"));
        }
        let output: U256 = q["outputAmount"]
            .as_str()
            .and_then(|a| a.parse().ok())
            .ok_or("Across : outputAmount absent")?;
        // Garde-fou : jamais plus de 1 % de frais.
        if output < input * U256::from(99u64) / U256::from(100u64) {
            return Err(format!(
                "Across : frais trop élevés ({output} pour {input})"
            ));
        }
        let num = |k: &str| {
            q[k].as_str()
                .and_then(|v| v.parse::<u32>().ok())
                .or(q[k].as_u64().map(|v| v as u32))
        };
        let (Some(ts), Some(deadline), Some(excl)) = (
            num("timestamp"),
            num("fillDeadline"),
            num("exclusivityDeadline"),
        ) else {
            return Err("Across : paramètres de dépôt absents".into());
        };
        let relayer: Address = q["exclusiveRelayer"]
            .as_str()
            .and_then(|a| a.parse().ok())
            .unwrap_or(Address::ZERO);
        let shown = usd_str(amount);
        if self.cfg.dry_run {
            self.log(
                "bridge_usdg",
                "robinhood",
                &shown,
                None,
                "Across → USDC Ethereum",
            );
            return Ok(());
        }
        let p = ProviderBuilder::new()
            .wallet(self.cfg.wallet())
            .connect_http(self.cfg.rpc_robinhood.parse().map_err(s)?);
        approve_exact(&p, USDG_ROBINHOOD, self.cfg.hot, spoke, input).await?;
        let receipt = ISpokePool::new(spoke, &p)
            .depositV3(
                self.cfg.hot,
                self.cfg.hot,
                USDG_ROBINHOOD,
                USDC_ETHEREUM,
                input,
                output,
                U256::from(1u64),
                relayer,
                ts,
                deadline,
                excl,
                Bytes::new(),
            )
            .send()
            .await
            .map_err(s)
            .map_err(e("Across"))?
            .with_timeout(Some(Duration::from_secs(300)))
            .get_receipt()
            .await
            .map_err(s)?;
        if !receipt.status() {
            return Err("Across : transaction échouée".into());
        }
        self.log(
            "bridge_usdg",
            "robinhood",
            &shown,
            Some(&format!("{:#x}", receipt.transaction_hash)),
            "Across → USDC Ethereum",
        );
        Ok(())
    }

    /// Convertit `amount` d'USDC Ethereum en TAO par la route la plus avantageuse (TAO Intents
    /// ou ChangeNOW), ou par celle qui répond. Renvoie la route utilisée.
    async fn convert_to_tao(&self, amount: i64, max_bps: i64) -> R<&'static str> {
        let mut errors = Vec::new();
        let mut routes = Vec::new();
        let intents = match self.quote_intents(amount).await {
            Ok(q) => Some(q),
            Err(m) => {
                errors.push(format!("TAO Intents : {m}"));
                None
            }
        };
        if let Some(key) = &self.cfg.changenow_key {
            let (quotes, errs) = self.quote_changenow(key, amount, intents.as_ref()).await;
            routes.extend(quotes.into_iter().map(Route::ChangeNow));
            errors.extend(errs.into_iter().map(|m| format!("ChangeNOW : {m}")));
        }
        if let Some(q) = intents {
            routes.push(Route::Intents(q));
        }
        let Some(route) = pick_route(routes, max_bps, &mut errors) else {
            return Err(format!(
                "aucune route de conversion : {}",
                errors.join(" ; ")
            ));
        };
        let name = route.name();
        match route {
            Route::Intents(q) => self.open_tao_intent(amount, q, max_bps).await?,
            Route::ChangeNow(q) => self.send_changenow(amount, q).await?,
        }
        Ok(name)
    }

    /// Estimations ChangeNOW, en taux fixe (garanti) et en taux flottant (souvent moins cher,
    /// mais le montant final peut varier un peu) : les deux sont mises en concurrence. Le coût
    /// est mesuré au prix de marché CoinGecko, ou à défaut au prix implicite de TAO Intents.
    async fn quote_changenow(
        &self,
        key: &str,
        amount: i64,
        intents: Option<&IntentsQuote>,
    ) -> (Vec<ChangeNowQuote>, Vec<String>) {
        let from_amount = format!("{:.6}", amount as f64 / NANO as f64);
        let usd = amount as f64 / NANO as f64;
        let market_wei = match crate::swaps::tao_price_usd(&self.http).await {
            Some(p) => usd / p * 1e18,
            None => match intents {
                Some(q) => {
                    q.output.saturating_to::<u128>() as f64 / (1.0 - q.rate_bps as f64 / 10_000.0)
                }
                None => return (vec![], vec!["prix du TAO inconnu".into()]),
            },
        };
        let (mut quotes, mut errors) = (Vec::new(), Vec::new());
        for fixed in [true, false] {
            let flow = if fixed { "fixed-rate" } else { "standard" };
            // Valeurs sûres dans une URL : symboles fixes et montant décimal.
            let url = format!(
                "{}/exchange/estimated-amount?fromCurrency=usdc&toCurrency=tao\
                 &fromNetwork=eth&toNetwork=tao&fromAmount={from_amount}&flow={flow}\
                 &type=direct{}",
                crate::swaps::CHANGENOW_API,
                if fixed { "&useRateId=true" } else { "" }
            );
            let r = match self
                .http
                .get(url)
                .header("x-changenow-api-key", key)
                .timeout(Duration::from_secs(30))
                .send()
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    errors.push(format!("{flow} : {e}"));
                    continue;
                }
            };
            let status = r.status();
            let v: serde_json::Value = r.json().await.unwrap_or_default();
            let rate_id = v["rateId"].as_str().map(String::from);
            match tao_wei(&v["toAmount"]) {
                Some(output) if status.is_success() && (!fixed || rate_id.is_some()) => quotes
                    .push(ChangeNowQuote {
                        output,
                        rate_bps: cost_bps(output, market_wei),
                        rate_id: if fixed { rate_id } else { None },
                    }),
                _ => errors.push(format!(
                    "{flow} : {} {}",
                    status.as_u16(),
                    v["message"]
                        .as_str()
                        .unwrap_or("")
                        .chars()
                        .take(120)
                        .collect::<String>()
                )),
            }
        }
        (quotes, errors)
    }

    /// Crée l'échange ChangeNOW (TAO livré à l'adresse SS58 miroir, remboursement au portefeuille
    /// chaud) et lui envoie exactement `amount` d'USDC.
    async fn send_changenow(&self, amount: i64, q: ChangeNowQuote) -> R<()> {
        let key = self.cfg.changenow_key.as_deref().ok_or("clé absente")?;
        let input = units(amount);
        let shown = format!(
            "{} → {:.4} TAO",
            usd_str(amount),
            q.output.saturating_to::<u128>() as f64 / 1e18
        );
        let flow = if q.rate_id.is_some() {
            "fixed-rate"
        } else {
            "standard"
        };
        if self.cfg.dry_run {
            let note = format!("ChangeNOW {flow}, {} pb", q.rate_bps);
            self.log("convert", "ethereum", &shown, None, &note);
            return Ok(());
        }
        let mut body = serde_json::json!({
            "fromCurrency": "usdc",
            "fromNetwork": "eth",
            "toCurrency": "tao",
            "toNetwork": "tao",
            "fromAmount": format!("{:.6}", amount as f64 / NANO as f64),
            "address": self.cfg.hot_ss58,
            "refundAddress": format!("{}", self.cfg.hot),
            "flow": flow,
            "type": "direct",
        });
        if let Some(id) = &q.rate_id {
            body["rateId"] = id.as_str().into();
        }
        let ex: serde_json::Value = self
            .http
            .post(format!("{}/exchange", crate::swaps::CHANGENOW_API))
            .header("x-changenow-api-key", key)
            .json(&body)
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .map_err(s)?
            .error_for_status()
            .map_err(s)?
            .json()
            .await
            .map_err(s)?;
        // L'échange doit livrer à notre adresse, attendre notre montant, et ne pas avoir dérivé
        // de plus de 1 % depuis l'estimation.
        let payin: Address = ex["payinAddress"]
            .as_str()
            .and_then(|a| a.parse().ok())
            .ok_or("ChangeNOW : adresse de dépôt absente")?;
        let expected = tao_wei(&ex["toAmount"]).unwrap_or(U256::ZERO);
        let from_ok = ex["fromAmount"]
            .as_f64()
            .is_some_and(|a| ((a * 1e6).round() as u128) == input.saturating_to::<u128>());
        if ex["payoutAddress"].as_str() != Some(self.cfg.hot_ss58.as_str())
            || !from_ok
            || expected < q.output * U256::from(99u64) / U256::from(100u64)
        {
            return Err("ChangeNOW : échange incohérent avec la demande".into());
        }
        let id = ex["id"].as_str().unwrap_or("?").to_string();
        let p = ProviderBuilder::new()
            .wallet(self.cfg.wallet())
            .connect_http(self.cfg.rpc_ethereum.parse().map_err(s)?);
        let receipt = IERC20::new(USDC_ETHEREUM, &p)
            .transfer(payin, input)
            .send()
            .await
            .map_err(s)
            .map_err(e("envoi à ChangeNOW"))?
            .with_timeout(Some(Duration::from_secs(600)))
            .get_receipt()
            .await
            .map_err(s)?;
        if !receipt.status() {
            return Err("envoi à ChangeNOW : transaction échouée".into());
        }
        // En cas d'échec de l'échange, ChangeNOW rembourse l'USDC au portefeuille chaud ; la
        // part Chutes est alors remise à convertir (voir `settle_conversions`).
        self.ledger
            .open_conversion("ChangeNOW", amount, gwei(expected), invoices::unix_now())
            .map_err(s)?;
        self.log(
            "convert",
            "ethereum",
            &shown,
            Some(&format!("{:#x}", receipt.transaction_hash)),
            &format!("ChangeNOW {flow} {id}, {} pb", q.rate_bps),
        );
        Ok(())
    }

    async fn quote_intents(&self, amount: i64) -> R<IntentsQuote> {
        let input = units(amount);
        let fill_deadline = (invoices::unix_now() + 300) as u32;
        let body = serde_json::json!({
            "originChainId": "1",
            "destinationChainId": "964",
            "inputTokenAddress": format!("{USDC_ETHEREUM}"),
            "outputTokenAddress": format!("{NATIVE}"),
            "inputAmount": input.to_string(),
            "userAddress": format!("{}", self.cfg.hot),
            "recipient": format!("{}", self.cfg.hot),
            "fillDeadline": fill_deadline,
        });
        let q: serde_json::Value = self
            .http
            .post("https://www.tao.com/api/v1/intents/quotes")
            .json(&body)
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .map_err(s)?
            .error_for_status()
            .map_err(s)?
            .json()
            .await
            .map_err(s)?;
        let settler: Address = q["approvalSpender"]
            .as_str()
            .and_then(|a| a.parse().ok())
            .ok_or("TAO Intents : contrat absent du devis")?;
        if !KNOWN_SETTLERS.contains(&settler) {
            return Err(format!(
                "TAO Intents : contrat inconnu {settler}, à vérifier"
            ));
        }
        let rate_bps = q["fees"]["effectiveRateBps"].as_i64().unwrap_or(i64::MAX);
        let output: U256 = q["quote"]["preview"]["outputs"][0]["amount"]
            .as_str()
            .and_then(|a| a.parse().ok())
            .ok_or("TAO Intents : montant de sortie absent")?;
        Ok(IntentsQuote {
            settler,
            output,
            rate_bps,
            fill_deadline,
        })
    }

    async fn open_tao_intent(&self, amount: i64, q: IntentsQuote, max_bps: i64) -> R<()> {
        let settler = q.settler;
        let input = units(amount);
        if self.cfg.dry_run {
            let shown = format!(
                "{} → {:.4} TAO",
                usd_str(amount),
                q.output.saturating_to::<u128>() as f64 / 1e18
            );
            let note = format!("{} pb", q.rate_bps);
            self.log("convert", "ethereum", &shown, None, &note);
            return Ok(());
        }
        let p = ProviderBuilder::new()
            .wallet(self.cfg.wallet())
            .connect_http(self.cfg.rpc_ethereum.parse().map_err(s)?);
        let s_contract = ISettler::new(settler, &p);
        if s_contract.paused().call().await.map_err(s)? {
            return Err("TAO Intents en pause".into());
        }
        if s_contract
            .ONCHAIN_ORDER_DATA_TYPEHASH()
            .call()
            .await
            .map_err(s)?
            != TYPEHASH_9737
        {
            return Err("TAO Intents : format d'ordre inconnu, à vérifier".into());
        }
        let fee = s_contract.protocolFeeBps().call().await.map_err(s)?;
        if fee > MAX_PROTOCOL_FEE_BPS {
            return Err(format!(
                "TAO Intents : frais du protocole trop élevés ({fee} pb)"
            ));
        }
        approve_exact(&p, USDC_ETHEREUM, self.cfg.hot, settler, input).await?;
        // L'autorisation et les autres devis ont pu prendre du temps : un devis trop proche de
        // sa date limite est refait, pour que l'ordre ait le temps d'être livré.
        let q = if u64::from(q.fill_deadline) < invoices::unix_now() + 180 {
            let n = self.quote_intents(amount).await?;
            if n.settler != settler {
                return Err("TAO Intents : contrat changé entre deux devis".into());
            }
            if n.rate_bps > max_bps {
                return Err(format!("TAO Intents : coût trop élevé ({} pb)", n.rate_bps));
            }
            n
        } else {
            q
        };
        let IntentsQuote {
            output,
            rate_bps: rate,
            fill_deadline,
            ..
        } = q;
        let shown = format!(
            "{} → {:.4} TAO",
            usd_str(amount),
            output.saturating_to::<u128>() as f64 / 1e18
        );
        let data = OrderData9737 {
            user: self.cfg.hot,
            inputTokenToSwapFrom: Address::ZERO,
            poolFee: alloy::primitives::aliases::U24::ZERO,
            inputAmountToSwapFrom: U256::ZERO,
            swapDeadline: 0,
            inputToken: USDC_ETHEREUM,
            inputAmount: input,
            outputToken: NATIVE,
            outputAmount: output,
            destinationChainId: U256::from(964u64),
            recipient: self.cfg.hot.into_word(),
            maxProtocolFeeBps: fee,
            subtensorData: Bytes::new(),
            refundTo: self.cfg.hot,
        };
        let order = ISettler::OnchainCrossChainOrder {
            fillDeadline: fill_deadline,
            orderDataType: TYPEHASH_9737,
            orderData: Bytes::from(data.abi_encode()),
        };
        let receipt = s_contract
            .open(order)
            .send()
            .await
            .map_err(s)
            .map_err(e("ordre TAO Intents"))?
            .with_timeout(Some(Duration::from_secs(300)))
            .get_receipt()
            .await
            .map_err(s)?;
        if !receipt.status() {
            return Err("ordre TAO Intents : transaction échouée".into());
        }
        // Si personne ne livre, TAO Intents rembourse l'USDC au portefeuille chaud ; la part
        // Chutes est alors remise à convertir (voir `settle_conversions`).
        self.ledger
            .open_conversion("TAO Intents", amount, gwei(output), invoices::unix_now())
            .map_err(s)?;
        self.log(
            "convert",
            "ethereum",
            &shown,
            Some(&format!("{:#x}", receipt.transaction_hash)),
            &format!("{rate} pb"),
        );
        Ok(())
    }

    /// 4. Marge → trésorerie froide (l'USDG d'abord, puis l'USDC).
    async fn forward_margin(&self) -> R<()> {
        let usdc = nano(self.stable_balance(Method::EthereumUsdc).await?);
        let usdg = nano(self.stable_balance(Method::RobinhoodUsdg).await?);
        let keep = keep_on_hot(
            self.ledger.counter(TO_CONVERT),
            self.ledger.total_balances(),
        );
        let mut excess = usdc + usdg - keep;
        if excess < MIN_FORWARD_USD * NANO {
            return Ok(());
        }
        for (m, have, token) in [
            (Method::RobinhoodUsdg, usdg, USDG_ROBINHOOD),
            (Method::EthereumUsdc, usdc, USDC_ETHEREUM),
        ] {
            let send = excess.min(have);
            if send < MIN_FORWARD_USD * NANO {
                continue;
            }
            excess -= send;
            let shown = usd_str(send);
            if self.cfg.dry_run {
                self.log(
                    "margin_to_cold",
                    m.id(),
                    &shown,
                    None,
                    &format!("{}", self.cfg.cold),
                );
                continue;
            }
            let p = ProviderBuilder::new()
                .wallet(self.cfg.wallet())
                .connect_http(self.cfg.rpc_of(m).parse().map_err(s)?);
            let receipt = IERC20::new(token, &p)
                .transfer(self.cfg.cold, units(send))
                .send()
                .await
                .map_err(s)
                .map_err(e("envoi à la trésorerie froide"))?
                .with_timeout(Some(Duration::from_secs(600)))
                .get_receipt()
                .await
                .map_err(s)?;
            if !receipt.status() {
                return Err("envoi à la trésorerie froide : transaction échouée".into());
            }
            self.log(
                "margin_to_cold",
                m.id(),
                &shown,
                Some(&format!("{:#x}", receipt.transaction_hash)),
                &format!("{}", self.cfg.cold),
            );
        }
        Ok(())
    }
}

/// Autorise exactement `amount` (jamais d'autorisation illimitée).
async fn approve_exact<P: Provider>(
    p: &P,
    token: Address,
    owner: Address,
    spender: Address,
    amount: U256,
) -> R<()> {
    let t = IERC20::new(token, p);
    if t.allowance(owner, spender).call().await.map_err(s)? >= amount {
        return Ok(());
    }
    let r = t
        .approve(spender, amount)
        .send()
        .await
        .map_err(s)
        .map_err(e("autorisation"))?
        .with_timeout(Some(Duration::from_secs(600)))
        .get_receipt()
        .await
        .map_err(s)?;
    if r.status() {
        Ok(())
    } else {
        Err("autorisation : transaction échouée".into())
    }
}

/// Tâche de fond.
pub async fn run(ex: Arc<Executor>) {
    loop {
        ex.tick().await;
        tokio::time::sleep(EVERY).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ss58_decodes_known_accounts() {
        // Compte de développement « Alice ».
        assert_eq!(
            hex::encode(ss58_pubkey("5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY").unwrap()),
            "d43593c715fdd31c61141abd04a99fd6822c8558854ccde39a5684e7a56da27d"
        );
        // Une lettre changée : somme de contrôle fausse.
        assert!(ss58_pubkey("5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQZ").is_none());
        assert!(ss58_pubkey("0x1234").is_none());
    }

    #[test]
    fn hot_wallet_mirror_address() {
        let hot: Address = "0x47Fb2cb81c3090D3A08414da3086558ad1750370"
            .parse()
            .unwrap();
        assert_eq!(
            evm_mirror_ss58(hot),
            "5FWNyYe8NnftQYhxj5Syakw6y1STgRxC5cahxnVeGNEpgyVh"
        );
        let alice = ss58_pubkey("5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY").unwrap();
        assert_eq!(
            ss58_encode(&alice),
            "5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY"
        );
    }

    #[test]
    fn routes_are_picked_by_tao_delivered() {
        let tao = |x: u64| U256::from(x) * U256::from(1_000_000_000_000_000u64);
        let intents = |out, bps| {
            Route::Intents(IntentsQuote {
                settler: Address::ZERO,
                output: tao(out),
                rate_bps: bps,
                fill_deadline: 0,
            })
        };
        let cn = |out, bps| {
            Route::ChangeNow(ChangeNowQuote {
                output: tao(out),
                rate_bps: bps,
                rate_id: None,
            })
        };
        let mut errs = Vec::new();
        let r = pick_route(vec![cn(530, 180), intents(535, 90)], 300, &mut errs).unwrap();
        assert_eq!(r.name(), "TAO Intents");
        let r = pick_route(vec![cn(530, 180), intents(400, 900)], 300, &mut errs).unwrap();
        assert_eq!(r.name(), "ChangeNOW");
        assert_eq!(errs.len(), 1);
        assert!(pick_route(vec![cn(1, 5000)], 300, &mut errs).is_none());
        // 100 $ à 185,36 $ le TAO : 0,5395 TAO au marché ; 0,5287 livrés = 2 % de coût.
        let market = 100.0 / 185.36 * 1e18;
        assert_eq!(
            cost_bps(U256::from(528_700_000_000_000_000u128), market),
            200
        );
        assert_eq!(
            tao_wei(&serde_json::json!(0.5287)),
            Some(U256::from(528_700_000_000_000_000u128))
        );
    }

    /// Sur le réseau : estimation ChangeNOW réelle pour 100 $ d'USDC → TAO, avec la clé de
    /// `CHANGENOW_API_KEY`. Rien n'est créé. `cargo test -p mycel-gateway -- --ignored real_changenow --nocapture`
    #[tokio::test]
    #[ignore]
    async fn real_changenow_tao_estimate() {
        let key = std::env::var("CHANGENOW_API_KEY").expect("CHANGENOW_API_KEY");
        let http = reqwest::Client::builder()
            .user_agent("mycel-gateway-test")
            .build()
            .unwrap();
        for flow in ["fixed-rate", "standard"] {
            let r = http
                .get(format!(
                    "{}/exchange/estimated-amount?fromCurrency=usdc&toCurrency=tao\
                     &fromNetwork=eth&toNetwork=tao&fromAmount=100&flow={flow}&type=direct",
                    crate::swaps::CHANGENOW_API
                ))
                .header("x-changenow-api-key", key.trim())
                .send()
                .await
                .unwrap();
            let status = r.status();
            let v: serde_json::Value = r.json().await.unwrap_or_default();
            let price = crate::swaps::tao_price_usd(&http).await.unwrap();
            let cost = tao_wei(&v["toAmount"]).map(|o| cost_bps(o, 100.0 / price * 1e18));
            println!(
                "{flow} : {status} toAmount={} coût={cost:?} pb {}",
                v["toAmount"], v["message"]
            );
        }
    }

    #[test]
    fn batches() {
        assert_eq!(batch_size(100 * NANO, Some(500.0)), 0);
        assert_eq!(batch_size(700 * NANO, Some(500.0)), 700 * NANO);
        assert_eq!(batch_size(9000 * NANO, Some(500.0)), 2000 * NANO);
        // Solde Chutes bas : petit lot accepté.
        assert_eq!(batch_size(30 * NANO, Some(10.0)), 30 * NANO);
        assert_eq!(batch_size(10 * NANO, Some(10.0)), 0);
    }

    /// Sur le réseau : simule `open()` sur le vrai contrat TAO Intents avec un vrai devis, depuis
    /// le portefeuille chaud (vide). Un ordre bien encodé échoue au transfert de l'USDC, pas sur une
    /// erreur de format. Rien n'est envoyé. `cargo test -p mycel-gateway -- --ignored real_open`
    #[tokio::test]
    #[ignore]
    async fn real_open_simulation() {
        let hot: Address = "0x47Fb2cb81c3090D3A08414da3086558ad1750370"
            .parse()
            .unwrap();
        let http = reqwest::Client::new();
        let deadline = (invoices::unix_now() + 300) as u32;
        let q: serde_json::Value = http
            .post("https://www.tao.com/api/v1/intents/quotes")
            .json(&serde_json::json!({
                "originChainId": "1", "destinationChainId": "964",
                "inputTokenAddress": format!("{USDC_ETHEREUM}"), "outputTokenAddress": format!("{NATIVE}"),
                "inputAmount": "500000000", "userAddress": format!("{hot}"), "recipient": format!("{hot}"),
                "fillDeadline": deadline,
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let settler: Address = q["approvalSpender"].as_str().unwrap().parse().unwrap();
        assert!(KNOWN_SETTLERS.contains(&settler));
        let output: U256 = q["quote"]["preview"]["outputs"][0]["amount"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        let p = ProviderBuilder::new()
            .connect_http("https://ethereum-rpc.publicnode.com".parse().unwrap());
        let c = ISettler::new(settler, &p);
        let fee = c.protocolFeeBps().call().await.unwrap();
        let data = OrderData9737 {
            user: hot,
            inputTokenToSwapFrom: Address::ZERO,
            poolFee: alloy::primitives::aliases::U24::ZERO,
            inputAmountToSwapFrom: U256::ZERO,
            swapDeadline: 0,
            inputToken: USDC_ETHEREUM,
            inputAmount: U256::from(500_000_000u64),
            outputToken: NATIVE,
            outputAmount: output,
            destinationChainId: U256::from(964u64),
            recipient: hot.into_word(),
            maxProtocolFeeBps: fee,
            subtensorData: Bytes::new(),
            refundTo: hot,
        };
        let order = ISettler::OnchainCrossChainOrder {
            fillDeadline: deadline,
            orderDataType: TYPEHASH_9737,
            orderData: Bytes::from(data.abi_encode()),
        };
        let Err(err) = c.open(order).from(hot).call().await else {
            panic!("la simulation aurait dû échouer : portefeuille vide");
        };
        let msg = format!("{err:?}");
        println!("refus attendu : {msg}");
        assert!(!msg.contains("FullSettler__"), "erreur de format : {msg}");
    }

    /// Sur le réseau : simule le dépôt Across (Robinhood) et le transfert `0x800` (Bittensor),
    /// sans rien envoyer. `cargo test -p mycel-gateway -- --ignored real_across --nocapture`
    #[tokio::test]
    #[ignore]
    async fn real_across_and_tao_transfer_simulation() {
        let hot: Address = "0x47Fb2cb81c3090D3A08414da3086558ad1750370"
            .parse()
            .unwrap();
        let http = reqwest::Client::new();
        let q: serde_json::Value = http
            .get(format!(
                "https://app.across.to/api/suggested-fees?inputToken={USDG_ROBINHOOD}\
                 &outputToken={USDC_ETHEREUM}&originChainId=4663&destinationChainId=1\
                 &amount=100000000&depositor={hot}&recipient={hot}"
            ))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let num = |k: &str| {
            q[k].as_str()
                .and_then(|v| v.parse::<u32>().ok())
                .or(q[k].as_u64().map(|v| v as u32))
                .unwrap()
        };
        let p = ProviderBuilder::new()
            .connect_http("https://rpc.mainnet.chain.robinhood.com".parse().unwrap());
        let r = ISpokePool::new(ACROSS_SPOKE_ROBINHOOD, &p)
            .depositV3(
                hot,
                hot,
                USDG_ROBINHOOD,
                USDC_ETHEREUM,
                U256::from(100_000_000u64),
                q["outputAmount"].as_str().unwrap().parse().unwrap(),
                U256::from(1u64),
                q["exclusiveRelayer"].as_str().unwrap().parse().unwrap(),
                num("timestamp"),
                num("fillDeadline"),
                num("exclusivityDeadline"),
                Bytes::new(),
            )
            .from(hot)
            .call()
            .await;
        let msg = match r {
            Ok(_) => "accepté".to_string(),
            Err(e) => format!("{e:?}"),
        };
        println!("Across : {msg}");
        // Un paramètre faux donnerait InvalidQuoteTimestamp, InvalidFillDeadline, DisabledRoute…
        assert!(
            // 0x13be252b = InsufficientAllowance() : la route et les paramètres sont acceptés.
            msg.contains("0x13be252b") || msg.contains("allowance"),
            "{msg}"
        );

        let pubkey = ss58_pubkey("5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY").unwrap();
        let sp = ProviderBuilder::new().connect_http(RPC_SUBTENSOR.parse().unwrap());
        let gas = IBalanceTransfer::new(BALANCE_TRANSFER, &sp)
            .transfer(B256::from(pubkey))
            .value(U256::ZERO)
            .from(hot)
            .estimate_gas()
            .await;
        println!("transfert 0x800 (0 TAO) : {gas:?}");
    }

    #[test]
    fn keeps_what_is_still_owed() {
        // 200 $ dus à Chutes, 600 $ de soldes non dépensés (100 $ de réserve), 10 $ de roulement.
        assert_eq!(keep_on_hot(200 * NANO, 600 * NANO), 310 * NANO);
    }

    #[test]
    fn order_data_layout() {
        // 14 champs, dont un `bytes` : en-tête de 32 octets + 14 mots + longueur des bytes.
        let d = OrderData9737 {
            user: Address::repeat_byte(1),
            inputTokenToSwapFrom: Address::ZERO,
            poolFee: alloy::primitives::aliases::U24::ZERO,
            inputAmountToSwapFrom: U256::ZERO,
            swapDeadline: 0,
            inputToken: USDC_ETHEREUM,
            inputAmount: U256::from(500_000_000u64),
            outputToken: NATIVE,
            outputAmount: U256::from(1u64),
            destinationChainId: U256::from(964u64),
            recipient: Address::repeat_byte(1).into_word(),
            maxProtocolFeeBps: 30,
            subtensorData: Bytes::new(),
            refundTo: Address::repeat_byte(1),
        };
        let enc = d.abi_encode();
        assert_eq!(enc.len(), 32 + 14 * 32 + 32);
    }
}
