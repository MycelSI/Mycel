//! Portefeuille de l'application, pour recharger le solde Mycel, à la main ou automatiquement.
//!
//! Moyens acceptés : USDC sur Ethereum et USDG sur Robinhood Chain. Chaque recharge demande un
//! devis à la passerelle : un montant exact et une adresse de dépôt neuve, valable pour ce seul
//! dépôt. L'application vérifie le devis (chaîne, jeton, frais raisonnables), envoie le montant
//! exact à cette adresse, puis attend que la passerelle le crédite. Il n'y a rien à signer : le
//! lien entre le paiement et le compte, c'est l'adresse elle-même.
//!
//! La clé reste sur l'appareil. Plus tard, elle sera dérivée de la phrase de récupération.

use std::time::Duration;

use alloy::network::EthereumWallet;
use alloy::primitives::{Address, U256, address};
use alloy::providers::{Provider, ProviderBuilder};
use alloy::signers::local::PrivateKeySigner;
use alloy::sol;

use crate::chutes::{Client, Error};

sol! {
    #[sol(rpc)]
    interface IERC20 {
        function transfer(address to, uint256 amount) external returns (bool);
        function balanceOf(address owner) external view returns (uint256);
    }
}

const USDC_ETHEREUM: Address = address!("A0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48");
const USDG_ROBINHOOD: Address = address!("5fc5360d0400a0fd4f2af552add042d716f1d168");
/// Plafond d'une recharge, par prudence (la clé est sur l'appareil).
pub const MAX_TOPUP_USD: f64 = 500.0;
/// Frais acceptés au plus sur un devis (conversion et réseau), en part du crédit : au-delà, le
/// devis est refusé sans rien payer.
pub const MAX_FEE_SHARE: f64 = 0.05;
/// Frais fixes acceptés en plus, en dollars : le gas du balayage de l'adresse de dépôt ne dépend
/// pas du montant, et pèserait trop sur une petite recharge.
pub const MAX_FIXED_FEE_USD: f64 = 2.0;
/// Attente maximale du crédit après le paiement.
pub const MAX_CREDIT_WAIT: Duration = Duration::from_secs(20 * 60);

/// Moyen de paiement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    EthereumUsdc,
    RobinhoodUsdg,
}

impl Method {
    /// `ethereum:usdc` ou `robinhood:usdg`.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "ethereum:usdc" | "eth:usdc" => Some(Self::EthereumUsdc),
            "robinhood:usdg" | "rh:usdg" => Some(Self::RobinhoodUsdg),
            _ => None,
        }
    }

    /// Identifiant attendu par la passerelle.
    pub fn id(self) -> &'static str {
        match self {
            Self::EthereumUsdc => "ethereum:usdc",
            Self::RobinhoodUsdg => "robinhood:usdg",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::EthereumUsdc => "USDC sur Ethereum",
            Self::RobinhoodUsdg => "USDG sur Robinhood Chain",
        }
    }

    pub fn chain_id(self) -> u64 {
        match self {
            Self::EthereumUsdc => 1,
            Self::RobinhoodUsdg => 4663,
        }
    }

    /// Variable d'environnement qui remplace le nœud par défaut.
    pub fn rpc_env(self) -> &'static str {
        match self {
            Self::EthereumUsdc => "MYCEL_RPC_ETHEREUM",
            Self::RobinhoodUsdg => "MYCEL_RPC_ROBINHOOD",
        }
    }

    pub fn default_rpc(self) -> &'static str {
        match self {
            Self::EthereumUsdc => "https://ethereum-rpc.publicnode.com",
            Self::RobinhoodUsdg => "https://rpc.mainnet.chain.robinhood.com",
        }
    }

    pub fn token(self) -> Address {
        match self {
            Self::EthereumUsdc => USDC_ETHEREUM,
            Self::RobinhoodUsdg => USDG_ROBINHOOD,
        }
    }
}

fn err(context: &str, e: impl std::fmt::Display) -> Error {
    Error::Other(format!("{context} : {e}"))
}

/// Un devis de la passerelle, relu et vérifié avant tout paiement.
#[derive(Clone, Debug, PartialEq)]
pub struct Quote {
    pub invoice: String,
    pub address: Address,
    /// Montant exact à envoyer, en unités du jeton (6 décimales).
    pub send_units: U256,
    pub send_amount: String,
    pub credit_usd: f64,
    pub total_fee_usd: f64,
    pub expires_at: u64,
}

/// Vérifie qu'un devis correspond bien à ce qui a été demandé : même chaîne, même jeton, crédit
/// demandé, montant cohérent et frais raisonnables. Une passerelle fautive ou compromise ne peut
/// donc pas faire payer un autre jeton, une autre chaîne ou un montant démesuré.
pub fn check_quote(v: &serde_json::Value, method: Method, credit_usd: f64) -> Result<Quote, Error> {
    let bad = |m: &str| Error::Other(format!("devis refusé : {m}"));
    if v["method"].as_str() != Some(method.id())
        || v["chain_id"].as_u64() != Some(method.chain_id())
    {
        return Err(bad("autre moyen de paiement que celui demandé"));
    }
    let token: Address = v["token"]
        .as_str()
        .and_then(|t| t.parse().ok())
        .ok_or_else(|| bad("jeton illisible"))?;
    if token != method.token() {
        return Err(bad("jeton inattendu"));
    }
    let address: Address = v["address"]
        .as_str()
        .and_then(|a| a.parse().ok())
        .filter(|a: &Address| !a.is_zero())
        .ok_or_else(|| bad("adresse de dépôt illisible"))?;
    let send_units: U256 = v["send_units"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| bad("montant illisible"))?;
    let quoted = v["credit_usd"]
        .as_f64()
        .ok_or_else(|| bad("crédit absent"))?;
    if (quoted - credit_usd).abs() > 0.005 {
        return Err(bad("crédit différent de celui demandé"));
    }
    // Le montant envoyé, en dollars (1 unité = 10⁻⁶ $), doit couvrir le crédit sans dépasser
    // le plafond de frais.
    let send_usd = send_units.saturating_to::<u64>() as f64 / 1e6;
    if send_usd < credit_usd
        || send_usd > credit_usd * (1.0 + MAX_FEE_SHARE) + MAX_FIXED_FEE_USD + 0.01
    {
        return Err(bad(&format!(
            "{send_usd:.2} $ demandés pour {credit_usd:.2} $ de crédit"
        )));
    }
    Ok(Quote {
        invoice: v["invoice"]
            .as_str()
            .filter(|i| i.len() == 32 && i.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| bad("identifiant illisible"))?
            .to_string(),
        address,
        send_units,
        send_amount: v["send_amount"].as_str().unwrap_or_default().to_string(),
        credit_usd: quoted,
        total_fee_usd: v["total_fee_usd"].as_f64().unwrap_or(send_usd - quoted),
        expires_at: v["expires_at"].as_u64().unwrap_or(0),
    })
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

    /// Paie un devis : envoie exactement `send_units` du jeton à l'adresse de dépôt et attend
    /// que la transaction soit incluse. Vérifie d'abord que le nœud est sur la bonne chaîne et
    /// que le solde suffit. Renvoie le hash de la transaction.
    pub async fn pay(&self, method: Method, quote: &Quote, rpc_url: &str) -> Result<String, Error> {
        let url = rpc_url.parse().map_err(|e| err("adresse du nœud", e))?;
        let provider = ProviderBuilder::new()
            .wallet(EthereumWallet::from(self.signer.clone()))
            .connect_http(url);
        let chain = provider
            .get_chain_id()
            .await
            .map_err(|e| err("nœud injoignable", e))?;
        if chain != method.chain_id() {
            return Err(Error::Other(format!(
                "le nœud est sur la chaîne {chain}, pas sur {} ({})",
                method.chain_id(),
                method.label()
            )));
        }
        let erc20 = IERC20::new(method.token(), &provider);
        let have = erc20
            .balanceOf(self.address())
            .call()
            .await
            .map_err(|e| err("solde du portefeuille", e))?;
        if have < quote.send_units {
            return Err(Error::Other(format!(
                "portefeuille {} : solde insuffisant pour {} ({})",
                self.address(),
                quote.send_amount,
                method.label()
            )));
        }
        let receipt = erc20
            .transfer(quote.address, quote.send_units)
            .send()
            .await
            .map_err(|e| err("envoi du paiement", e))?
            .with_timeout(Some(Duration::from_secs(600)))
            .get_receipt()
            .await
            .map_err(|e| err("confirmation du paiement", e))?;
        if !receipt.status() {
            return Err(Error::Other("la transaction de paiement a échoué".into()));
        }
        Ok(format!("{:#x}", receipt.transaction_hash))
    }
}

/// Étapes d'une recharge, pour l'affichage.
pub enum Progress<'a> {
    Quoted(&'a Quote),
    Paid(&'a str),
}

/// Recharge le compte : devis, vérification, paiement, attente du crédit. Renvoie le nouveau
/// solde. `on_progress` reçoit chaque étape (affichage).
pub async fn top_up(
    client: &Client,
    wallet: &Wallet,
    method: Method,
    credit_usd: f64,
    rpc_url: &str,
    mut on_progress: impl FnMut(Progress<'_>),
) -> Result<f64, Error> {
    if !(credit_usd.is_finite() && credit_usd > 0.0 && credit_usd <= MAX_TOPUP_USD) {
        return Err(Error::Other(format!(
            "montant de recharge invalide (entre 0 et {MAX_TOPUP_USD} $)"
        )));
    }
    let v = client.deposit_quote(method.id(), credit_usd, None).await?;
    let quote = check_quote(&v, method, credit_usd)?;
    on_progress(Progress::Quoted(&quote));
    let tx = wallet.pay(method, &quote, rpc_url).await?;
    on_progress(Progress::Paid(&tx));
    let started = std::time::Instant::now();
    loop {
        let s = client.deposit_quote_status(&quote.invoice).await?;
        if s["status"].as_str() == Some("credited") {
            return Ok(s["balance_usd"].as_f64().unwrap_or(0.0));
        }
        if started.elapsed() > MAX_CREDIT_WAIT {
            return Err(Error::Other(format!(
                "paiement envoyé ({tx}) mais pas encore crédité : il le sera dès que la \
                 passerelle verra les confirmations (dépôt {})",
                quote.invoice
            )));
        }
        tokio::time::sleep(Duration::from_secs(15)).await;
    }
}

/// Réglage de la recharge automatique : sous `below_usd`, recharger de `amount_usd`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutoTopUp {
    pub method: Method,
    pub amount_usd: f64,
    pub below_usd: f64,
}

impl AutoTopUp {
    /// `ethereum:usdc:10` (moyen et montant) et un seuil.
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

    fn quote_json() -> serde_json::Value {
        serde_json::json!({
            "invoice": "00112233445566778899aabbccddeeff",
            "method": "ethereum:usdc",
            "chain_id": 1,
            "token": "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48",
            "symbol": "USDC",
            "address": "0x1111111111111111111111111111111111111111",
            "send_units": "20250000",
            "send_amount": "20.25",
            "credit_usd": 20.0,
            "total_fee_usd": 0.25,
            "expires_at": 1_800_000_000u64,
        })
    }

    #[test]
    fn a_good_quote_is_accepted() {
        let q = check_quote(&quote_json(), Method::EthereumUsdc, 20.0).unwrap();
        assert_eq!(q.send_units, U256::from(20_250_000u64));
        assert_eq!(q.invoice, "00112233445566778899aabbccddeeff");
    }

    #[test]
    fn a_bad_quote_is_refused_before_paying() {
        let check = |f: &dyn Fn(&mut serde_json::Value)| {
            let mut v = quote_json();
            f(&mut v);
            check_quote(&v, Method::EthereumUsdc, 20.0).is_err()
        };
        assert!(check(&|v| v["chain_id"] = 8453.into()));
        assert!(check(&|v| v["method"] = "robinhood:usdg".into()));
        assert!(check(
            &|v| v["token"] = "0x0000000000000000000000000000000000000001".into()
        ));
        assert!(check(
            &|v| v["address"] = "0x0000000000000000000000000000000000000000".into()
        ));
        assert!(check(&|v| v["credit_usd"] = 200.0.into()));
        // Frais au-delà de 5 % + 2 $ fixes (gas du balayage).
        assert!(check(&|v| v["send_units"] = "23500000".into()));
        let mut v = quote_json();
        v["send_units"] = "22900000".into();
        assert!(check_quote(&v, Method::EthereumUsdc, 20.0).is_ok());
        // Moins que le crédit.
        assert!(check(&|v| v["send_units"] = "19000000".into()));
        assert!(check(&|v| v["invoice"] = "../admin".into()));
        // Autre moyen que celui demandé.
        assert!(check_quote(&quote_json(), Method::RobinhoodUsdg, 20.0).is_err());
    }

    #[test]
    fn auto_top_up_spec() {
        let a = AutoTopUp::parse("ethereum:usdc:10", 2.0).unwrap();
        assert_eq!(a.method, Method::EthereumUsdc);
        assert_eq!(a.amount_usd, 10.0);
        assert!(a.should_top_up(1.99));
        assert!(!a.should_top_up(2.0));
        assert_eq!(
            AutoTopUp::parse("robinhood:usdg:25", 5.0).unwrap().method,
            Method::RobinhoodUsdg
        );
        assert!(AutoTopUp::parse("base:usdc:10", 2.0).is_none());
        assert!(AutoTopUp::parse("ethereum:usdc:100000", 2.0).is_none());
    }
}
