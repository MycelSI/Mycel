//! Portefeuille de l'application, pour recharger le solde Mycel, à la main ou automatiquement.
//!
//! Moyens acceptés : USDC sur Base, USDG et ETH sur Ethereum. L'application envoie les fonds
//! à la trésorerie annoncée par la passerelle, puis réclame le dépôt avec le hash de la
//! transaction, signé par la même adresse (`personal_sign`). La passerelle relit tout sur la
//! blockchain avant de créditer : elle n'a jamais accès à la clé.
//!
//! La clé reste sur l'appareil. Plus tard, elle sera dérivée de la phrase de récupération.

use std::time::Duration;

use alloy::network::{EthereumWallet, TransactionBuilder};
use alloy::primitives::{Address, U256};
use alloy::providers::{Provider, ProviderBuilder};
use alloy::rpc::types::TransactionRequest;
use alloy::signers::Signer;
use alloy::signers::local::PrivateKeySigner;
use alloy::sol;

use crate::chutes::{Client, Error};

sol! {
    #[sol(rpc)]
    interface IERC20 {
        function transfer(address to, uint256 amount) external returns (bool);
        function balanceOf(address owner) external view returns (uint256);
    }

    #[sol(rpc)]
    interface IAggregator {
        function latestRoundData() external view returns (
            uint80 roundId, int256 answer, uint256 startedAt, uint256 updatedAt, uint80 answeredInRound
        );
    }
}

const USDC_BASE: Address = alloy::primitives::address!("833589fCD6eDb6E08f4c7C32D4f71b54bdA02913");
const USDG_ETHEREUM: Address =
    alloy::primitives::address!("e343167631d89B6Ffc58B88d6b7fB0228795491D");
const CHAINLINK_ETH_USD: Address =
    alloy::primitives::address!("5f4eC3Df9cbd43714FE2740f5E3616155c5b8419");
/// Marge appliquée par la passerelle sur l'ETH (1 %) : on envoie un peu plus pour la couvrir.
const ETH_SPREAD_BPS: u64 = 100;
/// Plafond d'une recharge, par prudence (la clé est sur l'appareil).
pub const MAX_TOPUP_USD: f64 = 500.0;

/// Moyen de paiement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    BaseUsdc,
    EthereumUsdg,
    EthereumEth,
}

impl Method {
    /// `base:usdc`, `ethereum:usdg` ou `ethereum:eth`.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "base:usdc" => Some(Self::BaseUsdc),
            "ethereum:usdg" | "eth:usdg" => Some(Self::EthereumUsdg),
            "ethereum:eth" | "eth:eth" => Some(Self::EthereumEth),
            _ => None,
        }
    }

    /// Nom de la chaîne attendu par la passerelle.
    pub fn chain(self) -> &'static str {
        match self {
            Self::BaseUsdc => "base",
            Self::EthereumUsdg | Self::EthereumEth => "ethereum",
        }
    }

    /// Nœud public par défaut ; remplaçable par `MYCEL_RPC_BASE` / `MYCEL_RPC_ETHEREUM`.
    pub fn default_rpc(self) -> &'static str {
        match self {
            Self::BaseUsdc => "https://base-rpc.publicnode.com",
            Self::EthereumUsdg | Self::EthereumEth => "https://ethereum-rpc.publicnode.com",
        }
    }

    fn token(self) -> Option<Address> {
        match self {
            Self::BaseUsdc => Some(USDC_BASE),
            Self::EthereumUsdg => Some(USDG_ETHEREUM),
            Self::EthereumEth => None,
        }
    }
}

/// Message signé pour réclamer un dépôt. Doit rester identique à celui de la passerelle
/// (`mycel_gateway::deposits::claim_message`) : les deux tests partagent un vecteur.
pub fn claim_message(chain: &str, tx_hash: &str, account: &[u8; 32]) -> String {
    format!(
        "Mycel deposit\nchain: {chain}\ntx: {}\naccount: {}",
        tx_hash.to_ascii_lowercase(),
        hex::encode(account)
    )
}

fn err(context: &str, e: impl std::fmt::Display) -> Error {
    Error::Other(format!("{context} : {e}"))
}

/// Dollars → unités d'un stablecoin à 6 décimales, arrondi au centime.
fn stable_units(usd: f64) -> U256 {
    U256::from((usd * 100.0).round() as u64) * U256::from(10_000u64)
}

/// Dollars → wei au prix Chainlink (10⁻⁸ $), majoré pour couvrir la marge de la passerelle.
fn eth_wei(usd: f64, price_e8: U256) -> U256 {
    let cents = U256::from((usd * 100.0).round() as u64);
    // cents × 10⁻² $ / (prix × 10⁻⁸ $) × 10¹⁸ wei = cents × 10²⁴ / prix
    let wei = cents * U256::from(10u64).pow(U256::from(24u64)) / price_e8;
    wei * U256::from(10_000u64) / U256::from(10_000 - ETH_SPREAD_BPS) + U256::from(1u64)
}

pub struct Wallet {
    signer: PrivateKeySigner,
}

impl Wallet {
    /// Clé privée en hexadécimal (avec ou sans `0x`).
    pub fn from_hex(key: &str) -> Result<Self, Error> {
        let signer: PrivateKeySigner = key
            .trim()
            .trim_start_matches("0x")
            .parse()
            .map_err(|e| err("clé du portefeuille", e))?;
        Ok(Self { signer })
    }

    pub fn address(&self) -> Address {
        self.signer.address()
    }

    /// Envoie `usd` dollars à la trésorerie et attend que la transaction soit incluse.
    /// Renvoie le hash de la transaction.
    pub async fn pay(
        &self,
        method: Method,
        treasury: Address,
        usd: f64,
        rpc_url: &str,
    ) -> Result<String, Error> {
        if !(usd.is_finite() && usd > 0.0 && usd <= MAX_TOPUP_USD) {
            return Err(Error::Other(format!(
                "montant de recharge invalide (entre 0 et {MAX_TOPUP_USD} $)"
            )));
        }
        let url = rpc_url.parse().map_err(|e| err("adresse du nœud", e))?;
        let provider = ProviderBuilder::new()
            .wallet(EthereumWallet::from(self.signer.clone()))
            .connect_http(url);
        let pending = match method.token() {
            Some(token) => {
                let erc20 = IERC20::new(token, &provider);
                let amount = stable_units(usd);
                let have = erc20
                    .balanceOf(self.address())
                    .call()
                    .await
                    .map_err(|e| err("solde du portefeuille", e))?;
                if have < amount {
                    return Err(Error::Other(format!(
                        "portefeuille {} : solde insuffisant pour {usd} $",
                        self.address()
                    )));
                }
                erc20
                    .transfer(treasury, amount)
                    .send()
                    .await
                    .map_err(|e| err("envoi du paiement", e))?
            }
            None => {
                let feed = IAggregator::new(CHAINLINK_ETH_USD, &provider);
                let round = feed
                    .latestRoundData()
                    .call()
                    .await
                    .map_err(|e| err("prix ETH (Chainlink)", e))?;
                let price = U256::try_from(round.answer)
                    .ok()
                    .filter(|p| !p.is_zero())
                    .ok_or_else(|| Error::Other("prix ETH invalide".into()))?;
                let tx = TransactionRequest::default()
                    .with_to(treasury)
                    .with_value(eth_wei(usd, price));
                provider
                    .send_transaction(tx)
                    .await
                    .map_err(|e| err("envoi du paiement", e))?
            }
        };
        let receipt = pending
            .with_timeout(Some(Duration::from_secs(600)))
            .get_receipt()
            .await
            .map_err(|e| err("confirmation du paiement", e))?;
        if !receipt.status() {
            return Err(Error::Other("la transaction de paiement a échoué".into()));
        }
        Ok(format!("{:#x}", receipt.transaction_hash))
    }

    /// Signature de la réclamation (`personal_sign`), en hexadécimal `0x…`.
    pub async fn sign_claim(
        &self,
        chain: &str,
        tx_hash: &str,
        account: &[u8; 32],
    ) -> Result<String, Error> {
        let sig = self
            .signer
            .sign_message(claim_message(chain, tx_hash, account).as_bytes())
            .await
            .map_err(|e| err("signature", e))?;
        Ok(format!("0x{}", hex::encode(sig.as_bytes())))
    }
}

/// Recharge le compte : paie, signe, réclame et attend le crédit. Renvoie le nouveau solde.
pub async fn top_up(
    client: &Client,
    wallet: &Wallet,
    method: Method,
    usd: f64,
    rpc_url: &str,
) -> Result<f64, Error> {
    let info = client.deposit_info().await?;
    let treasury: Address = info["treasury"]
        .as_str()
        .and_then(|t| t.parse().ok())
        .ok_or_else(|| Error::Other("adresse de trésorerie absente".into()))?;
    let min = info["min_usd"].as_f64().unwrap_or(1.0);
    if usd < min {
        return Err(Error::Other(format!("recharge minimale : {min} $")));
    }
    let tx_hash = wallet.pay(method, treasury, usd, rpc_url).await?;
    let signature = wallet
        .sign_claim(method.chain(), &tx_hash, &client.account_id())
        .await?;
    client
        .claim_deposit(
            method.chain(),
            &tx_hash,
            &signature,
            Duration::from_secs(15 * 60),
        )
        .await
}

/// Réglage de la recharge automatique : sous `below_usd`, recharger de `amount_usd`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutoTopUp {
    pub method: Method,
    pub amount_usd: f64,
    pub below_usd: f64,
}

impl AutoTopUp {
    /// `base:usdc:10` (moyen et montant) et un seuil.
    pub fn parse(spec: &str, below_usd: f64) -> Option<Self> {
        let (method, amount) = spec.rsplit_once(':')?;
        let amount_usd: f64 = amount.parse().ok()?;
        (amount_usd > 0.0 && amount_usd <= MAX_TOPUP_USD && below_usd >= 0.0).then_some(Self {
            method: Method::parse(method)?,
            amount_usd,
            below_usd,
        })
    }

    pub fn should_top_up(&self, balance_usd: f64) -> bool {
        balance_usd < self.below_usd
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claim_message_vector() {
        // Même vecteur que mycel_gateway::deposits::tests::claim_message_vector.
        let m = claim_message(
            "base",
            "0xABCDEF0000000000000000000000000000000000000000000000000000000001",
            &[0x11; 32],
        );
        assert_eq!(
            m,
            "Mycel deposit\nchain: base\ntx: 0xabcdef0000000000000000000000000000000000000000000000000000000001\naccount: 1111111111111111111111111111111111111111111111111111111111111111"
        );
    }

    /// Signature de la clé 0x…01 sur `claim_message_vector` (RFC 6979 : déterministe).
    const CLIENT_SIGNATURE_VECTOR: &str = "0xb8b9a8efc76e85fde00263e096e7f07138c700e378f1a47b87bc5653bc4584575217897a9d762bda8a73dc641e6f91b80bddaee0d032bb49ca990e7018afb8801c";

    #[tokio::test]
    async fn signature_recovers_to_wallet_address() {
        let w =
            Wallet::from_hex("0x0000000000000000000000000000000000000000000000000000000000000001")
                .unwrap();
        assert_eq!(
            format!("{:#x}", w.address()),
            "0x7e5f4552091a69125d5dfcb7b8c2659029395bdf"
        );
        let sig = w.sign_claim("base", "0xab", &[0; 32]).await.unwrap();
        // 65 octets, v = 27 ou 28 : le format que la passerelle relit.
        assert_eq!(sig.len(), 2 + 130);
        assert!(sig.ends_with("1b") || sig.ends_with("1c"));
        // Vecteur repris dans mycel_gateway::deposits::tests::recovers_client_signature.
        let tx = "0xABCDEF0000000000000000000000000000000000000000000000000000000001";
        assert_eq!(
            w.sign_claim("base", tx, &[0x11; 32]).await.unwrap(),
            CLIENT_SIGNATURE_VECTOR
        );
    }

    #[test]
    fn amounts() {
        assert_eq!(stable_units(10.0), U256::from(10_000_000u64));
        assert_eq!(stable_units(0.015), U256::from(20_000u64));
        // 30 $ à 3000 $ l'ETH : 0,01 ETH, majoré de 1/0,99 pour la marge.
        let wei = eth_wei(30.0, U256::from(3000u64 * 100_000_000));
        assert_eq!(wei, U256::from(10_101_010_101_010_102u64));
    }

    #[test]
    fn auto_top_up_spec() {
        let a = AutoTopUp::parse("base:usdc:10", 2.0).unwrap();
        assert_eq!(a.method, Method::BaseUsdc);
        assert_eq!(a.amount_usd, 10.0);
        assert!(a.should_top_up(1.99));
        assert!(!a.should_top_up(2.0));
        assert_eq!(
            AutoTopUp::parse("ethereum:eth:25", 5.0).unwrap().method,
            Method::EthereumEth
        );
        assert!(AutoTopUp::parse("solana:usdc:10", 2.0).is_none());
        assert!(AutoTopUp::parse("base:usdc:100000", 2.0).is_none());
    }
}
