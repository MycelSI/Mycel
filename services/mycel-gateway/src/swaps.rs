//! Paiement en ZEC ou en XMR, par un service d'échange qui verse de l'USDC sur Ethereum.
//!
//! **Principe.** Rien ne change pour le reste du système : la passerelle crée un devis USDC
//! Ethereum ordinaire (adresse de dépôt unique, montant exact), puis demande à un service
//! d'échange, en taux fixe, de **livrer exactement ce montant d'USDC à cette adresse**. Le
//! service répond par une adresse ZEC ou XMR et un montant exact, que l'on transmet au client.
//! Quand l'USDC arrive, la surveillance habituelle crédite le compte, et l'exécuteur balaie et
//! convertit comme pour un dépôt en USDC. Mycel ne détient jamais de ZEC ni de XMR.
//!
//! **Services.** ZEC : NEAR Intents (1Click), puis ChangeNOW en secours. XMR : ChangeNOW. Les
//! frais du service s'ajoutent au montant que paie le client ; Mycel ne prend aucune commission
//! dessus. Un devis dont les frais d'échange dépassent [`MAX_SWAP_FEE_SHARE`] est refusé.
//!
//! **Vie privée.** La passerelle ne garde ni l'identifiant de l'échange ni l'adresse du client :
//! seul le devis USDC habituel est enregistré.

use std::time::Duration;

use serde::Serialize;

/// Durée de validité d'un devis payé par échange (confirmations ZEC/XMR et délai de l'échange).
pub const SWAP_QUOTE_TTL_SECS: u64 = 60 * 60;
/// Frais d'échange acceptés au plus, en part du montant livré.
pub const MAX_SWAP_FEE_SHARE: f64 = 0.05;

const ONECLICK_API: &str = "https://1click.chaindefuser.com/v0";
const ONECLICK_ZEC: &str = "nep141:zec.omft.near";
const ONECLICK_USDC_ETHEREUM: &str =
    "nep141:eth-0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48.omft.near";
pub const CHANGENOW_API: &str = "https://api.changenow.io/v2";
pub const COINGECKO_PRICE: &str = "https://api.coingecko.com/api/v3/simple/price";

/// Monnaie payée par le client.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Asset {
    #[serde(rename = "zcash:zec")]
    Zec,
    #[serde(rename = "monero:xmr")]
    Xmr,
}

impl Asset {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "zcash:zec" => Some(Self::Zec),
            "monero:xmr" => Some(Self::Xmr),
            _ => None,
        }
    }

    pub fn symbol(self) -> &'static str {
        match self {
            Self::Zec => "ZEC",
            Self::Xmr => "XMR",
        }
    }

    fn decimals(self) -> u32 {
        match self {
            Self::Zec => 8,
            Self::Xmr => 12,
        }
    }

    fn coingecko_id(self) -> &'static str {
        match self {
            Self::Zec => "zcash",
            Self::Xmr => "monero",
        }
    }
}

/// Réglages : clé ChangeNOW (`CHANGENOW_API_KEY`) et jeton 1Click facultatif (`ONECLICK_JWT`).
#[derive(Clone, Default)]
pub struct Config {
    changenow_key: Option<String>,
    oneclick_jwt: Option<String>,
}

impl Config {
    pub fn from_env() -> Self {
        let var = |k: &str| {
            std::env::var(k)
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        Self {
            changenow_key: var("CHANGENOW_API_KEY"),
            oneclick_jwt: var("ONECLICK_JWT"),
        }
    }

    /// Moyens disponibles avec ces réglages.
    pub fn available(&self, asset: Asset) -> bool {
        match asset {
            Asset::Zec => true,
            Asset::Xmr => self.changenow_key.is_some(),
        }
    }
}

/// Ce que le client doit envoyer.
#[derive(Clone, Debug, Serialize)]
pub struct PayWith {
    pub asset: Asset,
    pub provider: &'static str,
    /// Adresse ZEC ou XMR du service d'échange.
    pub deposit_address: String,
    /// Mémo ou identifiant à joindre, si le service en demande un.
    pub deposit_memo: Option<String>,
    /// Montant exact à envoyer, lisible (« 0.02818226 »).
    pub amount: String,
    /// Frais du service d'échange, en dollars, si le prix de marché est connu.
    pub swap_fee_usd: Option<f64>,
    /// Date limite pour que le paiement arrive chez le service (secondes Unix).
    pub pay_before: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum SwapError {
    /// Aucun service n'a pu faire le devis.
    Unavailable(String),
    /// Paramètre du client refusé (adresse de remboursement).
    Invalid(&'static str),
}

fn fmt_units(units: u128, decimals: u32) -> String {
    let base = 10u128.pow(decimals);
    let frac = format!("{:0width$}", units % base, width = decimals as usize);
    let frac = frac.trim_end_matches('0');
    if frac.is_empty() {
        (units / base).to_string()
    } else {
        format!("{}.{frac}", units / base)
    }
}

/// Montant décimal (« 0.0281 ») → plus petites unités, sans passer par les flottants.
pub fn parse_units(s: &str, decimals: u32) -> Option<u128> {
    let (int, frac) = s.trim().split_once('.').unwrap_or((s.trim(), ""));
    if frac.len() > decimals as usize
        || !int.bytes().all(|b| b.is_ascii_digit())
        || !frac.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let int: u128 = if int.is_empty() { 0 } else { int.parse().ok()? };
    let frac: u128 = format!("{frac:0<width$}", width = decimals as usize)
        .parse()
        .ok()?;
    int.checked_mul(10u128.pow(decimals))?.checked_add(frac)
}

/// Montant à envoyer donné par le service (texte ou nombre JSON) → plus petites unités. Un
/// nombre est arrondi **au-dessus** : envoyer un peu moins que prévu ferait échouer l'échange.
fn from_amount_units(v: &serde_json::Value, decimals: u32) -> Option<u128> {
    let units = match v {
        serde_json::Value::String(s) => parse_units(s, decimals)?,
        serde_json::Value::Number(n) => {
            let a = n.as_f64().filter(|a| a.is_finite() && *a > 0.0)?;
            // Une marge de 1e-9 unité absorbe l'imprécision des flottants avant l'arrondi.
            (a * 10f64.powi(decimals as i32) - 1e-9).ceil() as u128
        }
        _ => return None,
    };
    (units > 0).then_some(units)
}

/// Adresse de remboursement : caractères d'adresse seulement, longueur raisonnable. Le service
/// la vérifie ensuite pour de bon.
fn check_refund(asset: Asset, refund: Option<&str>) -> Result<Option<String>, SwapError> {
    let Some(r) = refund.map(str::trim).filter(|r| !r.is_empty()) else {
        return Ok(None);
    };
    let ok_chars = r.bytes().all(|b| b.is_ascii_alphanumeric());
    let ok_prefix = match asset {
        Asset::Zec => r.starts_with("t1") || r.starts_with("t3") || r.starts_with("u1"),
        Asset::Xmr => r.starts_with('4') || r.starts_with('8'),
    };
    if !ok_chars || !ok_prefix || !(26..=256).contains(&r.len()) {
        return Err(SwapError::Invalid("adresse de remboursement invalide"));
    }
    Ok(Some(r.to_string()))
}

/// Part des frais d'échange : valeur envoyée par le client par rapport au montant livré.
fn fee_share(paid_usd: f64, delivered_usd: f64) -> f64 {
    if delivered_usd <= 0.0 {
        return f64::INFINITY;
    }
    paid_usd / delivered_usd - 1.0
}

async fn market_price_usd(http: &reqwest::Client, asset: Asset) -> Option<f64> {
    let v: serde_json::Value = http
        .get(format!(
            "{COINGECKO_PRICE}?ids={}&vs_currencies=usd",
            asset.coingecko_id()
        ))
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json()
        .await
        .ok()?;
    v[asset.coingecko_id()]["usd"].as_f64().filter(|p| *p > 0.0)
}

/// Prix de marché du TAO en dollars (CoinGecko).
pub async fn tao_price_usd(http: &reqwest::Client) -> Option<f64> {
    let v: serde_json::Value = http
        .get(format!("{COINGECKO_PRICE}?ids=bittensor&vs_currencies=usd"))
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json()
        .await
        .ok()?;
    v["bittensor"]["usd"].as_f64().filter(|p| *p > 0.0)
}

/// Demande au service d'échange de livrer `settle_units` d'USDC Ethereum (6 décimales) à
/// `settle_address`, et renvoie ce que le client doit envoyer. Essaie les services dans l'ordre.
pub async fn create(
    http: &reqwest::Client,
    cfg: &Config,
    asset: Asset,
    settle_address: &str,
    settle_units: u128,
    refund: Option<&str>,
    pay_before: u64,
) -> Result<PayWith, SwapError> {
    let refund = check_refund(asset, refund)?;
    let mut errors = Vec::new();
    if asset == Asset::Zec {
        match &refund {
            Some(r) => match oneclick(http, cfg, settle_address, settle_units, r, pay_before).await
            {
                Ok(p) => return Ok(p),
                Err(e) => errors.push(format!("NEAR Intents : {e}")),
            },
            None => errors.push("NEAR Intents : adresse de remboursement ZEC requise".into()),
        }
    }
    if let Some(key) = &cfg.changenow_key {
        match changenow(
            http,
            key,
            asset,
            settle_address,
            settle_units,
            refund.as_deref(),
            pay_before,
        )
        .await
        {
            Ok(p) => return Ok(p),
            Err(e) => errors.push(format!("ChangeNOW : {e}")),
        }
    } else {
        errors.push("ChangeNOW : CHANGENOW_API_KEY absent".into());
    }
    Err(SwapError::Unavailable(errors.join(" ; ")))
}

fn iso8601(unix: u64) -> String {
    // Calendrier civil depuis des secondes Unix (algorithme de Howard Hinnant).
    let days = (unix / 86_400) as i64;
    let secs = unix % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.000Z",
        secs / 3600,
        secs / 60 % 60,
        secs % 60
    )
}

/// NEAR Intents (1Click), sortie exacte : ZEC natif → USDC Ethereum.
async fn oneclick(
    http: &reqwest::Client,
    cfg: &Config,
    settle_address: &str,
    settle_units: u128,
    refund: &str,
    pay_before: u64,
) -> Result<PayWith, String> {
    let body = serde_json::json!({
        "dry": false,
        "swapType": "EXACT_OUTPUT",
        "slippageTolerance": 100,
        "originAsset": ONECLICK_ZEC,
        "depositType": "ORIGIN_CHAIN",
        "destinationAsset": ONECLICK_USDC_ETHEREUM,
        "amount": settle_units.to_string(),
        "refundTo": refund,
        "refundType": "ORIGIN_CHAIN",
        "recipient": settle_address,
        "recipientType": "DESTINATION_CHAIN",
        "deadline": iso8601(pay_before),
    });
    let mut req = http
        .post(format!("{ONECLICK_API}/quote"))
        .json(&body)
        .timeout(Duration::from_secs(30));
    if let Some(jwt) = &cfg.oneclick_jwt {
        req = req.bearer_auth(jwt);
    }
    let resp = req.send().await.map_err(|e| e.to_string())?;
    let status = resp.status();
    let v: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(v["message"]
            .as_str()
            .unwrap_or("devis refusé")
            .chars()
            .take(200)
            .collect());
    }
    let q = &v["quote"];
    let r = &v["quoteRequest"];
    // Le devis doit livrer au moins le montant demandé, à notre adresse, en USDC Ethereum.
    let min_out: u128 = q["minAmountOut"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .ok_or("montant livré absent")?;
    if min_out < settle_units
        || !r["recipient"]
            .as_str()
            .is_some_and(|a| a.eq_ignore_ascii_case(settle_address))
        || r["destinationAsset"].as_str() != Some(ONECLICK_USDC_ETHEREUM)
    {
        return Err("devis incohérent avec la demande".into());
    }
    let deposit_address = q["depositAddress"]
        .as_str()
        .filter(|a| a.starts_with('t') && a.bytes().all(|b| b.is_ascii_alphanumeric()))
        .ok_or("adresse de dépôt absente")?
        .to_string();
    let amount_in: u128 = q["amountIn"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .ok_or("montant à envoyer absent")?;
    // Sans valeur en dollars, les frais ne peuvent pas être vérifiés : pas de devis.
    let p: f64 = q["amountInUsd"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .ok_or("valeur en dollars absente, frais invérifiables")?;
    let delivered_usd = settle_units as f64 / 1e6;
    let swap_fee_usd = Some(p - delivered_usd);
    if fee_share(p, delivered_usd) > MAX_SWAP_FEE_SHARE {
        return Err(format!(
            "frais d'échange trop élevés ({:.2} $ pour {delivered_usd:.2} $)",
            p - delivered_usd
        ));
    }
    Ok(PayWith {
        asset: Asset::Zec,
        provider: "NEAR Intents",
        deposit_address,
        deposit_memo: None,
        amount: fmt_units(amount_in, Asset::Zec.decimals()),
        swap_fee_usd,
        pay_before,
    })
}

/// ChangeNOW, taux fixe inversé (montant livré fixé) : ZEC ou XMR → USDC Ethereum.
async fn changenow(
    http: &reqwest::Client,
    key: &str,
    asset: Asset,
    settle_address: &str,
    settle_units: u128,
    refund: Option<&str>,
    pay_before: u64,
) -> Result<PayWith, String> {
    let to_amount = fmt_units(settle_units, 6);
    let from = asset.symbol().to_ascii_lowercase();
    let est: serde_json::Value = http
        // Valeurs sûres dans une URL : symboles fixes et montant décimal.
        .get(format!(
            "{CHANGENOW_API}/exchange/estimated-amount?fromCurrency={from}&toCurrency=usdc\
             &fromNetwork={from}&toNetwork=eth&toAmount={to_amount}&flow=fixed-rate\
             &type=reverse&useRateId=true"
        ))
        .header("x-changenow-api-key", key)
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let rate_id = est["rateId"].as_str().ok_or("taux fixe indisponible")?;
    let mut body = serde_json::json!({
        "fromCurrency": from,
        "toCurrency": "usdc",
        "fromNetwork": from,
        "toNetwork": "eth",
        "toAmount": to_amount,
        "address": settle_address,
        "flow": "fixed-rate",
        "type": "reverse",
        "rateId": rate_id,
    });
    if let Some(r) = refund {
        body["refundAddress"] = r.into();
    }
    let ex: serde_json::Value = http
        .post(format!("{CHANGENOW_API}/exchange"))
        .header("x-changenow-api-key", key)
        .json(&body)
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    // Le service doit livrer au moins le montant demandé, à notre adresse.
    let to_units = ex["toAmount"]
        .as_f64()
        .map(|a| format!("{a:.6}"))
        .or_else(|| ex["toAmount"].as_str().map(String::from))
        .and_then(|s| parse_units(&s, 6))
        .ok_or("montant livré absent")?;
    if to_units < settle_units
        || !ex["payoutAddress"]
            .as_str()
            .is_some_and(|a| a.eq_ignore_ascii_case(settle_address))
    {
        return Err("échange incohérent avec la demande".into());
    }
    let deposit_address = ex["payinAddress"]
        .as_str()
        .filter(|a| a.bytes().all(|b| b.is_ascii_alphanumeric()))
        .ok_or("adresse de dépôt absente")?
        .to_string();
    let amount_units =
        from_amount_units(&ex["fromAmount"], asset.decimals()).ok_or("montant à envoyer absent")?;
    let amount = fmt_units(amount_units, asset.decimals());
    let delivered_usd = settle_units as f64 / 1e6;
    // Sans prix de marché, les frais ne peuvent pas être vérifiés : pas de devis.
    let price = market_price_usd(http, asset)
        .await
        .ok_or("prix de marché inconnu, frais invérifiables")?;
    let f = amount_units as f64 / 10f64.powi(asset.decimals() as i32) * price - delivered_usd;
    let swap_fee_usd = Some(f);
    if fee_share(delivered_usd + f, delivered_usd) > MAX_SWAP_FEE_SHARE {
        return Err(format!(
            "frais d'échange trop élevés ({f:.2} $ pour {delivered_usd:.2} $)"
        ));
    }
    Ok(PayWith {
        asset,
        provider: "ChangeNOW",
        deposit_address,
        deposit_memo: ex["payinExtraId"]
            .as_str()
            .filter(|m| !m.is_empty())
            .map(String::from),
        amount,
        swap_fee_usd,
        pay_before,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_round_trip() {
        assert_eq!(fmt_units(2_818_226, 8), "0.02818226");
        assert_eq!(fmt_units(20_250_000, 6), "20.25");
        assert_eq!(fmt_units(5_000_000, 6), "5");
        assert_eq!(parse_units("20.25", 6), Some(20_250_000));
        assert_eq!(parse_units("20.250001", 6), Some(20_250_001));
        assert_eq!(parse_units("20.2500001", 6), None);
        assert_eq!(parse_units("-1", 6), None);
        assert_eq!(parse_units("1e3", 6), None);
    }

    #[test]
    fn amounts_to_send_never_round_down() {
        let j = |v: serde_json::Value| from_amount_units(&v, 12);
        assert_eq!(j(serde_json::json!("10")), Some(10_000_000_000_000));
        assert_eq!(fmt_units(j(serde_json::json!("10")).unwrap(), 12), "10");
        assert_eq!(j(serde_json::json!(0.123456781234)), Some(123_456_781_234));
        assert_eq!(
            from_amount_units(&serde_json::json!(0.1234567891), 8),
            Some(12_345_679)
        );
        assert_eq!(j(serde_json::json!(0)), None);
        assert_eq!(j(serde_json::json!("-1")), None);
    }

    #[test]
    fn dates_are_iso8601() {
        assert_eq!(iso8601(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso8601(1_795_975_790), "2026-11-29T18:09:50.000Z");
        assert_eq!(iso8601(951_782_400), "2000-02-29T00:00:00.000Z");
    }

    #[test]
    fn refund_addresses_are_checked() {
        assert!(check_refund(Asset::Zec, None).unwrap().is_none());
        assert!(check_refund(Asset::Zec, Some("  ")).unwrap().is_none());
        assert!(check_refund(Asset::Zec, Some("t1Hsc1LR8yKnbbe3twRp88p6vFfC5t7DLbs")).is_ok());
        assert!(check_refund(Asset::Zec, Some("zs1abc")).is_err());
        assert!(check_refund(Asset::Zec, Some("t1Hsc1LR8yKn\"; drop")).is_err());
        let xmr = "4".to_string() + &"A".repeat(94);
        assert!(check_refund(Asset::Xmr, Some(&xmr)).is_ok());
        assert!(check_refund(Asset::Xmr, Some("t1Hsc1LR8yKnbbe3twRp88p6vFfC5t7DLbs")).is_err());
    }

    #[test]
    fn fee_share_is_relative_to_what_is_delivered() {
        assert!((fee_share(20.84, 20.25) - 0.0291).abs() < 0.001);
        assert!(fee_share(1.0, 0.0).is_infinite());
    }

    /// Estimation ChangeNOW réelle, XMR (ou ZEC avec `ASSET=zec`) → USDC Ethereum en taux fixe
    /// inversé, pour plusieurs montants (la même requête que [`changenow`], sans créer
    /// d'échange). Avec `CHANGENOW_API_KEY` :
    /// `cargo test -p mycel-gateway -- --ignored real_changenow_swap --nocapture`
    #[tokio::test]
    #[ignore]
    async fn real_changenow_swap_estimate() {
        let key = std::env::var("CHANGENOW_API_KEY").expect("CHANGENOW_API_KEY");
        let http = reqwest::Client::builder()
            .user_agent("mycel-gateway-test")
            .build()
            .unwrap();
        let asset = match std::env::var("ASSET").as_deref() {
            Ok("zec") => Asset::Zec,
            _ => Asset::Xmr,
        };
        let from = asset.symbol().to_ascii_lowercase();
        let price = market_price_usd(&http, asset).await.unwrap();
        let mut shares = Vec::new();
        for usd in [20.25, 50.0, 100.0, 500.0] {
            let v: serde_json::Value = http
                .get(format!(
                    "{CHANGENOW_API}/exchange/estimated-amount?fromCurrency={from}\
                     &toCurrency=usdc&fromNetwork={from}&toNetwork=eth&toAmount={usd}\
                     &flow=fixed-rate&type=reverse&useRateId=true"
                ))
                .header("x-changenow-api-key", key.trim())
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            let sent = v["fromAmount"].as_f64().expect("fromAmount");
            assert!(v["rateId"].is_string(), "pas de taux fixe : {v}");
            let share = fee_share(sent * price, usd);
            println!(
                "{} à envoyer : {sent} ({:.2} $) pour {usd} USDC, frais {:.2} $ ({:.1} %)",
                asset.symbol(),
                sent * price,
                sent * price - usd,
                share * 100.0
            );
            shares.push(share);
        }
        // Les frais fixes pèsent sur les petits montants. XMR (seul service) doit passer à 100 $ ;
        // pour le ZEC, ChangeNOW n'est qu'un secours, plus cher que NEAR Intents.
        assert!(asset == Asset::Zec || shares[2] < MAX_SWAP_FEE_SHARE);
    }

    /// Devis réel NEAR Intents (lecture seule : `dry` n'engage rien, mais on passe par la vraie
    /// fonction avec une adresse de dépôt fictive) : `cargo test real_oneclick -- --ignored`.
    #[tokio::test]
    #[ignore]
    async fn real_oneclick_zec_quote() {
        let http = reqwest::Client::new();
        for usd in [20.25, 50.0, 100.0, 500.0] {
            let body = serde_json::json!({
                "dry": true, "swapType": "EXACT_OUTPUT", "slippageTolerance": 100,
                "originAsset": ONECLICK_ZEC, "depositType": "ORIGIN_CHAIN",
                "destinationAsset": ONECLICK_USDC_ETHEREUM,
                "amount": ((usd * 1e6) as u64).to_string(),
                "refundTo": "t1Hsc1LR8yKnbbe3twRp88p6vFfC5t7DLbs", "refundType": "ORIGIN_CHAIN",
                "recipient": "0x1111111111111111111111111111111111111111",
                "recipientType": "DESTINATION_CHAIN",
                "deadline": iso8601(crate::invoices::unix_now() + 3600),
            });
            let v: serde_json::Value = http
                .post(format!("{ONECLICK_API}/quote"))
                .json(&body)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            let paid: f64 = v["quote"]["amountInUsd"].as_str().unwrap().parse().unwrap();
            println!(
                "ZEC à envoyer : {} ({paid:.2} $) pour {usd} USDC, frais {:.2} $ ({:.1} %)",
                v["quote"]["amountInFormatted"],
                paid - usd,
                fee_share(paid, usd) * 100.0
            );
            assert!(fee_share(paid, usd) < MAX_SWAP_FEE_SHARE);
        }
    }
}
