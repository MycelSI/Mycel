//! Rapprochement horaire avec les chiffres réels de Chutes.
//!
//! Chutes publie, par heure et par modèle, les vrais jetons d'entrée et de sortie du compte
//! (`GET /users/{id}/usage?per_chute=true`). Chaque heure, la passerelle compare ses propres
//! cumuls (tous utilisateurs confondus) et recale le facteur de correction des jetons d'entrée.
//! Elle relève aussi le solde du compte Chutes.

use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;

use crate::usage::{HourAgg, Meter, current_hour};

const CHUTES_API: &str = "https://api.chutes.ai";
/// Délai après le début de l'heure, pour laisser Chutes finir de compter l'heure précédente.
const DELAY_AFTER_HOUR: Duration = Duration::from_secs(10 * 60);
/// On ne rapproche pas plus loin dans le passé.
const MAX_HOURS_BACK: u64 = 48;

#[derive(Deserialize)]
struct Me {
    user_id: String,
    #[serde(default)]
    balance: Option<f64>,
}

#[derive(Deserialize)]
struct UsagePage {
    items: Vec<UsageItem>,
}

#[derive(Deserialize)]
struct UsageItem {
    /// Début de l'heure, UTC : `2026-11-27T12:00:00`.
    bucket: String,
    chute_id: String,
    count: u64,
    input_tokens: u64,
    output_tokens: u64,
}

/// Jours depuis le 1970-01-01 pour une date du calendrier grégorien (algorithme de H. Hinnant).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (i64::from(m) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `2026-11-27T12:00:00` → heures depuis l'époque Unix.
pub fn parse_bucket(s: &str) -> Option<u64> {
    let (date, time) = s.split_once('T')?;
    let mut d = date.split('-');
    let y: i64 = d.next()?.parse().ok()?;
    let m: u32 = d.next()?.parse().ok()?;
    let day: u32 = d.next()?.parse().ok()?;
    let h: i64 = time.get(..2)?.parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&day) || !(0..24).contains(&h) {
        return None;
    }
    u64::try_from(days_from_civil(y, m, day) * 24 + h).ok()
}

async fn get_json<T: serde::de::DeserializeOwned>(
    http: &reqwest::Client,
    key: &str,
    url: String,
) -> Option<T> {
    let resp = http
        .get(url)
        .bearer_auth(key)
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .ok()?;
    resp.error_for_status().ok()?.json().await.ok()
}

/// Un tour de rapprochement : solde, puis heures terminées pas encore rapprochées.
async fn once(meter: &Meter, http: &reqwest::Client, key: &str) {
    let Some(me) = get_json::<Me>(http, key, format!("{CHUTES_API}/users/me")).await else {
        return;
    };
    if let Ok(mut b) = meter.chutes_balance.lock() {
        *b = me.balance;
    }
    let url = format!(
        "{CHUTES_API}/users/{}/usage?per_chute=true&limit=200",
        me.user_id
    );
    let Some(page) = get_json::<UsagePage>(http, key, url).await else {
        return;
    };
    let now = current_hour();
    for item in page.items {
        let Some(hour) = parse_bucket(&item.bucket) else {
            continue;
        };
        // Seulement les heures terminées, et pas trop anciennes.
        if hour >= now || hour + MAX_HOURS_BACK < now {
            continue;
        }
        meter.reconcile(
            &item.chute_id,
            hour,
            HourAgg {
                requests: item.count,
                input_tokens: item.input_tokens,
                output_tokens: item.output_tokens,
            },
        );
    }
}

/// Tâche de fond : un rapprochement au démarrage, puis chaque heure (10 min après le début).
pub async fn run(meter: Arc<Meter>, http: reqwest::Client, key: String) {
    loop {
        once(&meter, &http, &key).await;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let into_hour = Duration::from_secs(now % 3600);
        let wait = if into_hour < DELAY_AFTER_HOUR {
            DELAY_AFTER_HOUR - into_hour
        } else {
            Duration::from_secs(3600) - into_hour + DELAY_AFTER_HOUR
        };
        tokio::time::sleep(wait).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_chutes_buckets() {
        // 2026-11-27T12:00:00Z = 1795780800 s.
        assert_eq!(
            parse_bucket("2026-11-27T12:00:00"),
            Some(1_795_780_800 / 3600)
        );
        assert_eq!(parse_bucket("1970-01-01T00:00:00"), Some(0));
        assert_eq!(
            parse_bucket("2024-02-29T23:00:00"),
            Some(1_709_247_600 / 3600)
        );
        assert_eq!(parse_bucket("2026-13-01T00:00:00"), None);
        assert_eq!(parse_bucket("n'importe quoi"), None);
    }
}
