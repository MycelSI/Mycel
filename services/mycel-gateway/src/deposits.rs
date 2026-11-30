//! Dépôts en cryptomonnaies sur Ethereum et Base : USDC (Base), USDG et ETH (Ethereum).
//!
//! **Principe.** L'utilisateur (ou son application, pour la recharge automatique) envoie des
//! fonds à l'adresse de trésorerie, puis réclame le dépôt avec le hash de la transaction et une
//! signature de l'adresse qui a payé. La passerelle ne fait confiance à rien de ce que le client
//! affirme : elle relit la transaction et son reçu sur la blockchain, attend assez de
//! confirmations, et vérifie que la signature vient bien de l'expéditeur. Ainsi, personne ne
//! peut réclamer le paiement de quelqu'un d'autre en voyant passer son hash.
//!
//! **Montants.** USDC et USDG sont crédités au dollar près. L'ETH est converti au prix du flux
//! Chainlink ETH/USD lu sur Ethereum (refusé s'il a plus d'une heure), moins une petite marge
//! qui couvre la conversion.
//!
//! **Vie privée.** Seule une empreinte `SHA256(chaîne | hash)` est gardée, pour qu'un dépôt ne
//! soit crédité qu'une fois. Elle n'est pas reliée au compte. Avec les crédits anonymes, le
//! dépôt ne sera plus relié à l'usage du tout.

use std::time::Duration;

use k256::ecdsa::{RecoveryId, Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sha3::Keccak256;

use crate::billing::{AccountId, NANO};

/// `Transfer(address,address,uint256)`.
const TRANSFER_TOPIC: &str = "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";
pub const USDC_BASE: &str = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913";
pub const USDG_ETHEREUM: &str = "0xe343167631d89b6ffc58b88d6b7fb0228795491d";
/// Flux Chainlink ETH/USD sur Ethereum (8 décimales).
pub const CHAINLINK_ETH_USD: &str = "0x5f4ec3df9cbd43714fe2740f5e3616155c5b8419";
/// Décimales de l'USDC et de l'USDG.
const STABLE_DECIMALS: u32 = 6;
/// Marge sur l'ETH, en points de base (1 %).
pub const ETH_SPREAD_BPS: u128 = 100;
/// Âge maximal du prix Chainlink.
const MAX_PRICE_AGE_SECS: u64 = 3600;
/// Dépôt minimal crédité, en dollars.
pub const MIN_DEPOSIT_USD: i64 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Chain {
    Base,
    Ethereum,
}

impl Chain {
    pub fn name(self) -> &'static str {
        match self {
            Chain::Base => "base",
            Chain::Ethereum => "ethereum",
        }
    }

    /// Confirmations exigées avant de créditer.
    pub fn confirmations(self) -> u64 {
        match self {
            // Environ 20 s.
            Chain::Base => 10,
            // Environ 2 min 30.
            Chain::Ethereum => 12,
        }
    }

    /// Jetons acceptés sur cette chaîne.
    fn stablecoins(self) -> &'static [&'static str] {
        match self {
            Chain::Base => &[USDC_BASE],
            Chain::Ethereum => &[USDG_ETHEREUM],
        }
    }

    /// L'ETH natif n'est accepté que sur Ethereum.
    fn accepts_native(self) -> bool {
        self == Chain::Ethereum
    }
}

pub struct Config {
    /// Adresse de trésorerie (la même sur les deux chaînes), en minuscules.
    pub treasury: String,
    pub rpc_base: String,
    pub rpc_ethereum: String,
}

impl Config {
    pub fn from_env() -> Result<Option<Self>, String> {
        let Some(treasury) = crate::env_set("MYCEL_TREASURY_EVM") else {
            return Ok(None);
        };
        let treasury = treasury.trim().to_ascii_lowercase();
        if parse_address(&treasury).is_none() {
            return Err("MYCEL_TREASURY_EVM : adresse 0x… de 20 octets attendue".into());
        }
        Ok(Some(Self {
            treasury,
            rpc_base: crate::env_set("MYCEL_RPC_BASE")
                .unwrap_or_else(|| "https://base-rpc.publicnode.com".into()),
            rpc_ethereum: crate::env_set("MYCEL_RPC_ETHEREUM")
                .unwrap_or_else(|| "https://ethereum-rpc.publicnode.com".into()),
        }))
    }

    fn rpc(&self, chain: Chain) -> &str {
        match chain {
            Chain::Base => &self.rpc_base,
            Chain::Ethereum => &self.rpc_ethereum,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ClaimError {
    /// Requête mal formée.
    Invalid(&'static str),
    /// Pas encore assez de confirmations : réessayer plus tard.
    Pending { confirmations: u64, required: u64 },
    /// La transaction ne paie pas la trésorerie, a échoué, ou n'est pas signée par l'expéditeur.
    Rejected(&'static str),
    /// Moins que le minimum.
    TooSmall,
    /// Nœud injoignable ou réponse illisible.
    Rpc,
}

// ---------------------------------------------------------------------------
// Signature de la réclamation (EIP-191, `personal_sign`)
// ---------------------------------------------------------------------------

/// Message que l'expéditeur signe. Le même texte est construit par le client
/// (`mycel_core::wallet::claim_message`) : les deux tests partagent un vecteur.
pub fn claim_message(chain: Chain, tx_hash: &str, account: &AccountId) -> String {
    format!(
        "Mycel deposit\nchain: {}\ntx: {}\naccount: {}",
        chain.name(),
        tx_hash.to_ascii_lowercase(),
        hex::encode(account)
    )
}

fn keccak(data: &[u8]) -> [u8; 32] {
    Keccak256::digest(data).into()
}

/// Adresse (20 octets, minuscules, `0x…`) qui a signé `message` avec `personal_sign`.
pub fn recover_signer(message: &str, signature_hex: &str) -> Option<String> {
    let sig = hex::decode(signature_hex.strip_prefix("0x")?).ok()?;
    if sig.len() != 65 {
        return None;
    }
    let prefixed = format!("\x19Ethereum Signed Message:\n{}{message}", message.len());
    let digest = keccak(prefixed.as_bytes());
    let v = match sig[64] {
        27 | 28 => sig[64] - 27,
        0 | 1 => sig[64],
        _ => return None,
    };
    let signature = Signature::from_slice(&sig[..64]).ok()?;
    // Refuse les signatures « hautes » (malléables), comme Ethereum.
    if signature.normalize_s() != signature {
        return None;
    }
    let key =
        VerifyingKey::recover_from_prehash(&digest, &signature, RecoveryId::from_byte(v)?).ok()?;
    let point = key.to_sec1_point(false);
    let hash = keccak(&point.as_bytes()[1..]);
    Some(format!("0x{}", hex::encode(&hash[12..])))
}

// ---------------------------------------------------------------------------
// Lecture de la blockchain
// ---------------------------------------------------------------------------

fn parse_address(s: &str) -> Option<[u8; 20]> {
    let b = hex::decode(s.strip_prefix("0x")?).ok()?;
    b.try_into().ok()
}

pub fn is_tx_hash(s: &str) -> bool {
    s.len() == 66 && s.starts_with("0x") && s[2..].bytes().all(|b| b.is_ascii_hexdigit())
}

/// Quantité hexadécimale (`0x…`) en entier. Refuse ce qui dépasse 128 bits.
fn parse_quantity(s: &str) -> Option<u128> {
    let h = s.strip_prefix("0x")?.trim_start_matches('0');
    if h.is_empty() {
        return Some(0);
    }
    if h.len() > 32 {
        return None;
    }
    u128::from_str_radix(h, 16).ok()
}

/// Mot ABI de 32 octets (`0x` + 64 hex) en entier, 128 bits au plus.
fn parse_word(s: &str) -> Option<u128> {
    let h = s.strip_prefix("0x").unwrap_or(s);
    if h.len() != 64 || !h[..32].bytes().all(|b| b == b'0') {
        return None;
    }
    u128::from_str_radix(&h[32..], 16).ok()
}

/// Sujet indexé (32 octets) vers adresse en minuscules.
fn topic_address(topic: &str) -> Option<String> {
    let h = topic.strip_prefix("0x")?;
    if h.len() != 64 || !h[..24].bytes().all(|b| b == b'0') {
        return None;
    }
    Some(format!("0x{}", h[24..].to_ascii_lowercase()))
}

async fn rpc(
    http: &reqwest::Client,
    url: &str,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value, ClaimError> {
    let body = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    let resp: serde_json::Value = http
        .post(url)
        .json(&body)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|_| ClaimError::Rpc)?
        .json()
        .await
        .map_err(|_| ClaimError::Rpc)?;
    if !resp["error"].is_null() {
        return Err(ClaimError::Rpc);
    }
    Ok(resp["result"].clone())
}

/// Ce qu'une transaction confirmée a versé à la trésorerie.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Paid {
    pub from: String,
    /// Stablecoins, en unités de 10⁻⁶ dollar.
    pub stable_micro: u128,
    /// ETH natif, en wei.
    pub wei: u128,
}

/// Lit ce qu'une transaction (et son reçu) verse à `treasury`. Pure : testable sur un vrai reçu.
pub fn paid_to_treasury(
    chain: Chain,
    tx: &serde_json::Value,
    receipt: &serde_json::Value,
    treasury: &str,
) -> Result<Paid, ClaimError> {
    if receipt["status"].as_str() != Some("0x1") {
        return Err(ClaimError::Rejected("transaction échouée"));
    }
    let from = tx["from"]
        .as_str()
        .ok_or(ClaimError::Rpc)?
        .to_ascii_lowercase();
    let mut paid = Paid {
        from,
        ..Paid::default()
    };
    for log in receipt["logs"].as_array().into_iter().flatten() {
        let address = log["address"].as_str().unwrap_or("").to_ascii_lowercase();
        if !chain.stablecoins().contains(&address.as_str()) {
            continue;
        }
        let topics: Vec<&str> = log["topics"]
            .as_array()
            .map(|t| t.iter().filter_map(|x| x.as_str()).collect())
            .unwrap_or_default();
        if topics.len() != 3 || topics[0] != TRANSFER_TOPIC {
            continue;
        }
        if topic_address(topics[2]).as_deref() != Some(treasury) {
            continue;
        }
        let amount = log["data"]
            .as_str()
            .and_then(parse_word)
            .ok_or(ClaimError::Rpc)?;
        paid.stable_micro = paid.stable_micro.saturating_add(amount);
    }
    if chain.accepts_native()
        && tx["to"].as_str().map(str::to_ascii_lowercase).as_deref() == Some(treasury)
    {
        paid.wei = tx["value"]
            .as_str()
            .and_then(parse_quantity)
            .ok_or(ClaimError::Rpc)?;
    }
    if paid.stable_micro == 0 && paid.wei == 0 {
        return Err(ClaimError::Rejected(
            "cette transaction ne paie pas la trésorerie Mycel",
        ));
    }
    Ok(paid)
}

/// Prix ETH/USD de Chainlink, en unités de 10⁻⁸ dollar.
async fn eth_usd_price(http: &reqwest::Client, cfg: &Config) -> Result<u128, ClaimError> {
    // latestRoundData() → (roundId, answer, startedAt, updatedAt, answeredInRound)
    let out = rpc(
        http,
        &cfg.rpc_ethereum,
        "eth_call",
        serde_json::json!([{"to": CHAINLINK_ETH_USD, "data": "0xfeaf968c"}, "latest"]),
    )
    .await?;
    let h = out
        .as_str()
        .and_then(|s| s.strip_prefix("0x"))
        .ok_or(ClaimError::Rpc)?;
    if h.len() < 64 * 4 {
        return Err(ClaimError::Rpc);
    }
    let answer = parse_word(&h[64..128]).ok_or(ClaimError::Rpc)?;
    let updated_at = parse_word(&h[192..256]).ok_or(ClaimError::Rpc)? as u64;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if answer == 0 || now.saturating_sub(updated_at) > MAX_PRICE_AGE_SECS {
        return Err(ClaimError::Rpc);
    }
    Ok(answer)
}

/// Valeur créditée d'un dépôt, en nano-dollars.
pub fn credited_nano(paid: &Paid, eth_usd_e8: u128) -> i64 {
    let stable = paid.stable_micro.saturating_mul(1000);
    // wei × prix(10⁻⁸ $) / 10¹⁸ wei × 10⁹ nano = wei × prix / 10¹⁷
    let eth = paid
        .wei
        .saturating_mul(eth_usd_e8)
        .checked_div(100_000_000_000_000_000)
        .unwrap_or(0);
    let eth = eth.saturating_mul(10_000 - ETH_SPREAD_BPS) / 10_000;
    i64::try_from(stable.saturating_add(eth)).unwrap_or(i64::MAX)
}

/// Empreinte d'un dépôt, pour ne le créditer qu'une fois. Pas reliée au compte.
pub fn deposit_id(chain: Chain, tx_hash: &str) -> [u8; 32] {
    Sha256::digest(format!("{}|{}", chain.name(), tx_hash.to_ascii_lowercase())).into()
}

/// Vérifie une réclamation sur la blockchain et renvoie le montant à créditer (nano-dollars).
pub async fn verify_claim(
    http: &reqwest::Client,
    cfg: &Config,
    chain: Chain,
    tx_hash: &str,
    signature: &str,
    account: &AccountId,
) -> Result<i64, ClaimError> {
    if !is_tx_hash(tx_hash) {
        return Err(ClaimError::Invalid("hash de transaction invalide"));
    }
    let url = cfg.rpc(chain);
    let tx = rpc(
        http,
        url,
        "eth_getTransactionByHash",
        serde_json::json!([tx_hash]),
    )
    .await?;
    if tx.is_null() {
        return Err(ClaimError::Pending {
            confirmations: 0,
            required: chain.confirmations(),
        });
    }
    let receipt = rpc(
        http,
        url,
        "eth_getTransactionReceipt",
        serde_json::json!([tx_hash]),
    )
    .await?;
    let block = receipt["blockNumber"].as_str().and_then(parse_quantity);
    let Some(block) = block else {
        return Err(ClaimError::Pending {
            confirmations: 0,
            required: chain.confirmations(),
        });
    };
    let head = rpc(http, url, "eth_blockNumber", serde_json::json!([]))
        .await?
        .as_str()
        .and_then(parse_quantity)
        .ok_or(ClaimError::Rpc)?;
    let confirmations = (head.saturating_sub(block) + 1) as u64;
    if confirmations < chain.confirmations() {
        return Err(ClaimError::Pending {
            confirmations,
            required: chain.confirmations(),
        });
    }
    let paid = paid_to_treasury(chain, &tx, &receipt, &cfg.treasury)?;
    let signer = recover_signer(&claim_message(chain, tx_hash, account), signature)
        .ok_or(ClaimError::Invalid("signature illisible"))?;
    if signer != paid.from {
        return Err(ClaimError::Rejected(
            "la signature ne vient pas de l'adresse qui a payé",
        ));
    }
    let price = if paid.wei > 0 {
        eth_usd_price(http, cfg).await?
    } else {
        0
    };
    let amount = credited_nano(&paid, price);
    if amount < MIN_DEPOSIT_USD * NANO {
        return Err(ClaimError::TooSmall);
    }
    Ok(amount)
}

/// Ce que le client doit savoir pour payer.
pub fn info(cfg: &Config) -> serde_json::Value {
    serde_json::json!({
        "treasury": cfg.treasury,
        "min_usd": MIN_DEPOSIT_USD,
        "eth_spread_bps": ETH_SPREAD_BPS,
        "methods": [
            {"chain": "base", "asset": "usdc", "token": USDC_BASE, "decimals": STABLE_DECIMALS,
             "confirmations": Chain::Base.confirmations()},
            {"chain": "ethereum", "asset": "usdg", "token": USDG_ETHEREUM, "decimals": STABLE_DECIMALS,
             "confirmations": Chain::Ethereum.confirmations()},
            {"chain": "ethereum", "asset": "eth", "token": null, "decimals": 18,
             "confirmations": Chain::Ethereum.confirmations(), "price_feed": CHAINLINK_ETH_USD},
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use k256::ecdsa::SigningKey;

    /// Signe comme `personal_sign` (v = 27 ou 28).
    pub fn sign(key: &SigningKey, message: &str) -> String {
        let prefixed = format!("\x19Ethereum Signed Message:\n{}{message}", message.len());
        let digest = keccak(prefixed.as_bytes());
        let (sig, recid) = key.sign_prehash_recoverable(&digest);
        let mut out = sig.to_bytes().to_vec();
        out.push(27 + recid.to_byte());
        format!("0x{}", hex::encode(out))
    }

    #[test]
    fn claim_message_vector() {
        // Même vecteur que mycel_core::wallet::tests::claim_message_vector.
        let m = claim_message(
            Chain::Base,
            "0xABCDEF0000000000000000000000000000000000000000000000000000000001",
            &[0x11; 32],
        );
        assert_eq!(
            m,
            "Mycel deposit\nchain: base\ntx: 0xabcdef0000000000000000000000000000000000000000000000000000000001\naccount: 1111111111111111111111111111111111111111111111111111111111111111"
        );
    }

    #[test]
    fn recovers_known_address() {
        // Clé privée 0x…01 : adresse bien connue 0x7e5f…bdf.
        let mut k = [0u8; 32];
        k[31] = 1;
        let key = SigningKey::from_slice(&k).unwrap();
        let sig = sign(&key, "hello");
        assert_eq!(
            recover_signer("hello", &sig).as_deref(),
            Some("0x7e5f4552091a69125d5dfcb7b8c2659029395bdf")
        );
        // Un autre message ne donne pas la même adresse.
        assert_ne!(
            recover_signer("hellO", &sig).as_deref(),
            Some("0x7e5f4552091a69125d5dfcb7b8c2659029395bdf")
        );
        assert_eq!(recover_signer("hello", "0x1234"), None);
    }

    #[test]
    fn recovers_client_signature() {
        // Signée par mycel_core::wallet (clé 0x…01) sur le vecteur de claim_message_vector.
        let m = claim_message(
            Chain::Base,
            "0xABCDEF0000000000000000000000000000000000000000000000000000000001",
            &[0x11; 32],
        );
        let sig = "0xb8b9a8efc76e85fde00263e096e7f07138c700e378f1a47b87bc5653bc4584575217897a9d762bda8a73dc641e6f91b80bddaee0d032bb49ca990e7018afb8801c";
        assert_eq!(
            recover_signer(&m, sig).as_deref(),
            Some("0x7e5f4552091a69125d5dfcb7b8c2659029395bdf")
        );
    }

    fn word(n: u128) -> String {
        format!("0x{n:064x}")
    }

    fn topic(addr: &str) -> String {
        format!("0x{:0>64}", addr.trim_start_matches("0x"))
    }

    const TREASURY: &str = "0x1111111111111111111111111111111111111111";
    const PAYER: &str = "0x2222222222222222222222222222222222222222";

    #[test]
    fn reads_usdc_transfer_to_treasury_only() {
        let tx = serde_json::json!({"from": PAYER, "to": USDC_BASE, "value": "0x0"});
        let receipt = serde_json::json!({"status": "0x1", "logs": [
            // 25 USDC vers la trésorerie : compte.
            {"address": USDC_BASE, "topics": [TRANSFER_TOPIC, topic(PAYER), topic(TREASURY)], "data": word(25_000_000)},
            // Vers quelqu'un d'autre : ignoré.
            {"address": USDC_BASE, "topics": [TRANSFER_TOPIC, topic(PAYER), topic(PAYER)], "data": word(99_000_000)},
            // Faux jeton qui imite un Transfer : ignoré.
            {"address": PAYER, "topics": [TRANSFER_TOPIC, topic(PAYER), topic(TREASURY)], "data": word(1_000_000_000)},
        ]});
        let paid = paid_to_treasury(Chain::Base, &tx, &receipt, TREASURY).unwrap();
        assert_eq!(paid.stable_micro, 25_000_000);
        assert_eq!(paid.from, PAYER);
        assert_eq!(credited_nano(&paid, 0), 25 * NANO);
        // L'USDG n'est pas accepté sur Base.
        let receipt = serde_json::json!({"status": "0x1", "logs": [
            {"address": USDG_ETHEREUM, "topics": [TRANSFER_TOPIC, topic(PAYER), topic(TREASURY)], "data": word(5_000_000)},
        ]});
        assert!(paid_to_treasury(Chain::Base, &tx, &receipt, TREASURY).is_err());
    }

    #[test]
    fn reads_eth_with_chainlink_price_and_spread() {
        // 0,01 ETH à 3000 $ : 30 $, moins 1 % = 29,70 $.
        let tx = serde_json::json!({"from": PAYER, "to": TREASURY, "value": format!("0x{:x}", 10_000_000_000_000_000u128)});
        let receipt = serde_json::json!({"status": "0x1", "logs": []});
        let paid = paid_to_treasury(Chain::Ethereum, &tx, &receipt, TREASURY).unwrap();
        assert_eq!(credited_nano(&paid, 3000 * 100_000_000), 29_700_000_000);
        // Pas d'ETH natif sur Base.
        assert!(paid_to_treasury(Chain::Base, &tx, &receipt, TREASURY).is_err());
        // Transaction échouée.
        let failed = serde_json::json!({"status": "0x0", "logs": []});
        assert!(paid_to_treasury(Chain::Ethereum, &tx, &failed, TREASURY).is_err());
    }

    #[test]
    fn deposit_ids_ignore_case_but_not_chain() {
        let h = "0xAB00000000000000000000000000000000000000000000000000000000000000";
        assert_eq!(
            deposit_id(Chain::Base, h),
            deposit_id(Chain::Base, &h.to_lowercase())
        );
        assert_ne!(deposit_id(Chain::Base, h), deposit_id(Chain::Ethereum, h));
    }

    /// Sur le réseau : relit un vrai virement USDC récent sur Base, en prenant son destinataire
    /// comme trésorerie. `cargo test -p mycel-gateway -- --ignored real_base`
    #[tokio::test]
    #[ignore]
    async fn real_base_usdc_transfer() {
        let http = reqwest::Client::new();
        let url = "https://base-rpc.publicnode.com";
        let head = rpc(&http, url, "eth_blockNumber", serde_json::json!([]))
            .await
            .unwrap();
        let head = parse_quantity(head.as_str().unwrap()).unwrap();
        let logs = rpc(
            &http,
            url,
            "eth_getLogs",
            serde_json::json!([{"address": USDC_BASE, "topics": [TRANSFER_TOPIC],
                "fromBlock": format!("0x{:x}", head - 2), "toBlock": format!("0x{head:x}")}]),
        )
        .await
        .unwrap();
        let log = logs
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["topics"].as_array().unwrap().len() == 3)
            .unwrap();
        let hash = log["transactionHash"].as_str().unwrap();
        let treasury = topic_address(log["topics"][2].as_str().unwrap()).unwrap();
        let tx = rpc(
            &http,
            url,
            "eth_getTransactionByHash",
            serde_json::json!([hash]),
        )
        .await
        .unwrap();
        let receipt = rpc(
            &http,
            url,
            "eth_getTransactionReceipt",
            serde_json::json!([hash]),
        )
        .await
        .unwrap();
        let paid = paid_to_treasury(Chain::Base, &tx, &receipt, &treasury).unwrap();
        let expected = parse_word(log["data"].as_str().unwrap()).unwrap();
        assert!(paid.stable_micro >= expected);
        println!(
            "{hash} : {} USDC vers {treasury}",
            paid.stable_micro as f64 / 1e6
        );
    }

    /// Sur le réseau : prix ETH/USD de Chainlink, frais.
    #[tokio::test]
    #[ignore]
    async fn real_chainlink_price() {
        let cfg = Config {
            treasury: TREASURY.into(),
            rpc_base: String::new(),
            rpc_ethereum: "https://ethereum-rpc.publicnode.com".into(),
        };
        let p = eth_usd_price(&reqwest::Client::new(), &cfg).await.unwrap();
        println!("ETH/USD = {:.2} $", p as f64 / 1e8);
        assert!(p > 100 * 100_000_000);
    }
}
