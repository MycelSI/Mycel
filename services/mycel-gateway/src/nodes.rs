//! Nœuds Mycel : des ponts Tor tenus par des volontaires, que l'application utilise comme
//! premier relais (au lieu du pont Snowflake du Tor Project).
//!
//! - Enregistrement : l'opérateur signe un message avec son portefeuille (`personal_sign`), et
//!   son nœud sert `/.well-known/mycel-node` avec le même portefeuille : l'adresse est bien la
//!   sienne (sinon on pourrait enregistrer le nœud d'un autre sous son portefeuille).
//! - Sondes : toutes les [`PROBE_EVERY`], chaque nœud est joint comme le ferait le navigateur
//!   (WebSocket sur `/tor`), et le pont Tor derrière doit répondre en TLS.
//! - L'application reçoit quelques ponts en ligne au hasard ([`Nodes::bridges`]).
//!
//! Sondes protégées contre la redirection vers le réseau interne : le nom est résolu ici, toutes
//! ses adresses doivent être publiques, et la connexion part vers l'adresse vérifiée.
//!
//! Aucune promesse de récompense ici : seulement la disponibilité mesurée.

use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Intervalle entre deux sondes d'un nœud.
pub const PROBE_EVERY: Duration = Duration::from_secs(10 * 60);
const PROBE_TIMEOUT: Duration = Duration::from_secs(12);
/// Sondes simultanées au plus.
const PROBE_PARALLEL: usize = 16;
/// Un message signé reste valable une heure.
const SIGNED_FOR: i64 = 3600;
const MAX_NODES_PER_WALLET: i64 = 20;
const MAX_NODES: i64 = 5000;
/// Ponts donnés à l'application à chaque demande.
const BRIDGES_GIVEN: usize = 8;
/// En ligne : la dernière sonde a réussi, et elle date de moins de ceci.
const ONLINE_WITHIN: i64 = 30 * 60;
/// Nœud retiré après tant de jours sans une sonde réussie.
const FORGET_AFTER_DAYS: i64 = 14;
const HOURS_KEPT: i64 = 30 * 24;

/// Empreinte, pont, enregistrement, dernière sonde, dernière sonde réussie.
type NodeRow = (String, String, i64, Option<i64>, Option<i64>, bool);

pub struct Nodes {
    db: Mutex<Connection>,
    /// Sondes vers des adresses privées permises (essais locaux seulement).
    allow_private: bool,
}

#[derive(Deserialize)]
pub struct Registration {
    pub bridge: String,
    pub fingerprint: String,
    pub wallet: String,
    pub issued: i64,
    pub signature: String,
}

#[derive(Serialize)]
pub struct Bridge {
    pub url: String,
    pub fingerprint: String,
}

#[derive(Serialize)]
pub struct NodeStats {
    pub fingerprint: String,
    pub host: String,
    pub online: bool,
    pub registered_at: i64,
    pub last_check: Option<i64>,
    pub last_ok: Option<i64>,
    pub uptime_24h: Option<f64>,
    pub uptime_7d: Option<f64>,
}

/// Le message que l'opérateur signe (construit à l'identique par la page /nodes du site).
pub fn registration_message(bridge: &str, fingerprint: &str, wallet: &str, issued: i64) -> String {
    format!(
        "Mycel node registration\nbridge: {bridge}\nfingerprint: {fingerprint}\nwallet: {wallet}\nissued: {issued}"
    )
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// `wss://nom/tor` (port 443 seulement) : renvoie le nom. Pas d'adresse IP écrite telle quelle,
/// pas d'identifiants, pas de requête.
pub fn parse_bridge(url: &str) -> Result<String, &'static str> {
    let rest = url
        .strip_prefix("wss://")
        .ok_or("the bridge address must start with wss://")?;
    let host = rest
        .strip_suffix("/tor")
        .ok_or("the bridge address must end with /tor")?;
    let valid = !host.is_empty()
        && host.len() <= 253
        && host.contains('.')
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
        && !host.starts_with('.')
        && !host.ends_with('.')
        && host.parse::<IpAddr>().is_err()
        // Pas un nom purement numérique (adresse IP déguisée).
        && !host.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    if valid {
        Ok(host.to_ascii_lowercase())
    } else {
        Err("invalid bridge host name")
    }
}

pub fn parse_fingerprint(fp: &str) -> Result<String, &'static str> {
    let fp = fp.trim().to_ascii_uppercase();
    if fp.len() == 40 && fp.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(fp)
    } else {
        Err("the fingerprint must be 40 hexadecimal characters")
    }
}

/// Adresse joignable sur Internet (ni privée, ni locale, ni réservée).
fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                || v4.is_multicast()
                || o[0] == 0
                || (o[0] == 100 && (64..128).contains(&o[1])) // CGNAT
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)
                || (o[0] == 198 && (o[1] == 18 || o[1] == 19))
                || o[0] >= 240)
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public(IpAddr::V4(v4));
            }
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00 // ULA
                || (s[0] & 0xffc0) == 0xfe80 // lien local
                || s[0] == 0x2001 && s[1] == 0x0db8 // documentation
                || s[0] == 0x0064 && s[1] == 0xff9b) // NAT64
        }
    }
}

impl Nodes {
    pub fn open(path: &Path, allow_private: bool) -> rusqlite::Result<Arc<Self>> {
        let db = Connection::open(path)?;
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE IF NOT EXISTS nodes (
                 fingerprint   TEXT PRIMARY KEY,
                 wallet        TEXT NOT NULL,
                 bridge        TEXT NOT NULL,
                 registered_at INTEGER NOT NULL,
                 last_check    INTEGER,
                 last_ok       INTEGER,
                 -- Résultat de la dernière sonde (1 : réussie).
                 up            INTEGER NOT NULL DEFAULT 0
             );
             CREATE INDEX IF NOT EXISTS nodes_wallet ON nodes(wallet);
             CREATE TABLE IF NOT EXISTS node_hours (
                 fingerprint TEXT NOT NULL,
                 hour        INTEGER NOT NULL,
                 ok          INTEGER NOT NULL,
                 total       INTEGER NOT NULL,
                 PRIMARY KEY (fingerprint, hour)
             );",
        )?;
        Ok(Arc::new(Self {
            db: Mutex::new(db),
            allow_private,
        }))
    }

    #[cfg(test)]
    fn in_memory() -> Arc<Self> {
        Self::open(Path::new(":memory:"), true).unwrap()
    }

    /// Enregistre (ou met à jour) un nœud dont l'opérateur a prouvé qu'il le tient.
    pub async fn register(&self, req: &Registration) -> Result<(), (u16, String)> {
        let bad = |m: &str| (400u16, m.to_string());
        let host = parse_bridge(&req.bridge).map_err(bad)?;
        let fingerprint = parse_fingerprint(&req.fingerprint).map_err(bad)?;
        let wallet: alloy::primitives::Address = req
            .wallet
            .trim()
            .parse()
            .map_err(|_| bad("invalid wallet address"))?;
        let wallet_hex = format!("{wallet:#x}");
        if (now() - req.issued).abs() > SIGNED_FOR {
            return Err(bad("the signed message has expired: sign it again"));
        }
        let sig: alloy::primitives::Signature = req
            .signature
            .trim()
            .parse()
            .map_err(|_| bad("invalid signature"))?;
        let message = registration_message(&req.bridge, &fingerprint, &wallet_hex, req.issued);
        let signer = sig
            .recover_address_from_msg(message)
            .map_err(|_| bad("invalid signature"))?;
        if signer != wallet {
            return Err((403, "the signature does not come from this wallet".into()));
        }
        {
            let db = self.db.lock().map_err(|_| (500, "database error".into()))?;
            let (mine, all): (i64, i64) = db
                .query_row(
                    "SELECT (SELECT COUNT(*) FROM nodes WHERE wallet = ?1 AND fingerprint != ?2),
                            (SELECT COUNT(*) FROM nodes)",
                    params![wallet_hex, fingerprint],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(|_| (500, "database error".into()))?;
            if mine >= MAX_NODES_PER_WALLET || all >= MAX_NODES {
                return Err((429, "too many nodes registered".into()));
            }
            // Les empreintes des ponts sont publiques (liste des ponts) : on ne laisse pas un
            // autre serveur reprendre celle d'un pont qui tourne. Une autre adresse n'est
            // acceptée que si l'ancienne ne répond plus depuis un jour (le pont a déménagé).
            let taken: bool = db
                .prepare(
                    "SELECT 1 FROM nodes WHERE fingerprint = ?1 AND bridge != ?2
                     AND COALESCE(last_ok, registered_at) >= ?3",
                )
                .and_then(|mut s| s.exists(params![fingerprint, req.bridge, now() - 86_400]))
                .map_err(|_| (500, "database error".into()))?;
            if taken {
                return Err((
                    409,
                    "this Tor bridge is already registered at another address".into(),
                ));
            }
        }
        // Le nœud lui-même doit confirmer : même portefeuille, même pont.
        let addr = self.resolve(&host).await.map_err(|e| (422, e))?;
        let claim = well_known(&host, addr).await.map_err(|e| {
            (
                422,
                format!("the node did not answer at https://{host}/.well-known/mycel-node: {e}"),
            )
        })?;
        let claimed_wallet = claim["wallet"].as_str().unwrap_or("").to_ascii_lowercase();
        let claimed_fp = claim["fingerprint"]
            .as_str()
            .unwrap_or("")
            .to_ascii_uppercase();
        if claimed_wallet != wallet_hex || claimed_fp != fingerprint {
            return Err((
                422,
                "the node announces another wallet or bridge than the signed message".into(),
            ));
        }
        probe_tunnel(&host, addr)
            .await
            .map_err(|e| (422, format!("the node's Tor bridge did not answer: {e}")))?;
        let t = now();
        let db = self.db.lock().map_err(|_| (500, "database error".into()))?;
        db.execute(
            "INSERT INTO nodes (fingerprint, wallet, bridge, registered_at, last_check, last_ok, up)
             VALUES (?1, ?2, ?3, ?4, ?4, ?4, 1)
             ON CONFLICT(fingerprint) DO UPDATE SET
                 wallet = excluded.wallet, bridge = excluded.bridge,
                 last_check = excluded.last_check, last_ok = excluded.last_ok, up = 1",
            params![fingerprint, wallet_hex, req.bridge, t],
        )
        .map_err(|_| (500, "database error".into()))?;
        record_hour(&db, &fingerprint, t, true);
        Ok(())
    }

    /// Résout le nom ; toutes ses adresses doivent être publiques. Renvoie la première.
    async fn resolve(&self, host: &str) -> Result<SocketAddr, String> {
        let addrs: Vec<SocketAddr> =
            tokio::time::timeout(Duration::from_secs(5), tokio::net::lookup_host((host, 443)))
                .await
                .map_err(|_| "name lookup timed out".to_string())?
                .map_err(|_| "unknown host name".to_string())?
                .collect();
        if addrs.is_empty() {
            return Err("unknown host name".into());
        }
        if !self.allow_private && addrs.iter().any(|a| !is_public(a.ip())) {
            return Err("the host name points to a private address".into());
        }
        Ok(addrs[0])
    }

    /// Quelques ponts en ligne, au hasard.
    pub fn bridges(&self) -> Vec<Bridge> {
        let Ok(db) = self.db.lock() else {
            return Vec::new();
        };
        let cutoff = now() - ONLINE_WITHIN;
        let Ok(mut stmt) = db.prepare(
            "SELECT bridge, fingerprint FROM nodes
             WHERE up = 1 AND last_check >= ?1
             ORDER BY random() LIMIT ?2",
        ) else {
            return Vec::new();
        };
        stmt.query_map(params![cutoff, BRIDGES_GIVEN as i64], |r| {
            Ok(Bridge {
                url: r.get(0)?,
                fingerprint: r.get(1)?,
            })
        })
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
    }

    /// Nœuds d'un portefeuille et leur disponibilité.
    pub fn stats(&self, wallet: &str) -> Vec<NodeStats> {
        let Ok(db) = self.db.lock() else {
            return Vec::new();
        };
        let t = now();
        let Ok(mut stmt) = db.prepare(
            "SELECT fingerprint, bridge, registered_at, last_check, last_ok, up FROM nodes
             WHERE wallet = ?1 ORDER BY registered_at",
        ) else {
            return Vec::new();
        };
        let rows: Vec<NodeRow> = stmt
            .query_map(params![wallet.to_ascii_lowercase()], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default();
        let uptime = |fp: &str, hours: i64| -> Option<f64> {
            let (ok, total): (i64, i64) = db
                .query_row(
                    "SELECT COALESCE(SUM(ok), 0), COALESCE(SUM(total), 0) FROM node_hours
                     WHERE fingerprint = ?1 AND hour >= ?2",
                    params![fp, t / 3600 - hours],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .ok()?;
            (total > 0).then(|| ok as f64 / total as f64)
        };
        rows.into_iter()
            .map(
                |(fp, bridge, registered_at, last_check, last_ok, up)| NodeStats {
                    host: parse_bridge(&bridge).unwrap_or_default(),
                    online: up && last_check.is_some_and(|c| c >= t - ONLINE_WITHIN),
                    uptime_24h: uptime(&fp, 24),
                    uptime_7d: uptime(&fp, 24 * 7),
                    fingerprint: fp,
                    registered_at,
                    last_check,
                    last_ok,
                },
            )
            .collect()
    }

    /// Nœuds en ligne, nœuds enregistrés, opérateurs.
    pub fn summary(&self) -> serde_json::Value {
        let Ok(db) = self.db.lock() else {
            return serde_json::json!({});
        };
        let cutoff = now() - ONLINE_WITHIN;
        let (online, total, operators): (i64, i64, i64) = db
            .query_row(
                "SELECT
                    (SELECT COUNT(*) FROM nodes
                     WHERE up = 1 AND last_check >= ?1),
                    (SELECT COUNT(*) FROM nodes),
                    (SELECT COUNT(DISTINCT wallet) FROM nodes)",
                params![cutoff],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap_or((0, 0, 0));
        serde_json::json!({ "online": online, "registered": total, "operators": operators })
    }

    fn all(&self) -> Vec<(String, String)> {
        let Ok(db) = self.db.lock() else {
            return Vec::new();
        };
        let Ok(mut stmt) = db.prepare("SELECT fingerprint, bridge FROM nodes") else {
            return Vec::new();
        };
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    fn record(&self, fingerprint: &str, ok: bool) {
        let Ok(db) = self.db.lock() else { return };
        let t = now();
        let _ = db.execute(
            "UPDATE nodes SET last_check = ?2, up = ?3, last_ok = CASE WHEN ?3 THEN ?2 ELSE last_ok END
             WHERE fingerprint = ?1",
            params![fingerprint, t, ok],
        );
        record_hour(&db, fingerprint, t, ok);
    }

    /// Oubli des vieux nœuds injoignables et des vieilles mesures.
    fn prune(&self) {
        let Ok(db) = self.db.lock() else { return };
        let t = now();
        let _ = db.execute(
            "DELETE FROM nodes WHERE COALESCE(last_ok, registered_at) < ?1",
            params![t - FORGET_AFTER_DAYS * 86_400],
        );
        let _ = db.execute(
            "DELETE FROM node_hours WHERE hour < ?1
                OR fingerprint NOT IN (SELECT fingerprint FROM nodes)",
            params![t / 3600 - HOURS_KEPT],
        );
    }

    async fn probe(&self, bridge: &str) -> bool {
        let Ok(host) = parse_bridge(bridge) else {
            return false;
        };
        let Ok(addr) = self.resolve(&host).await else {
            return false;
        };
        probe_tunnel(&host, addr).await.is_ok()
    }
}

fn record_hour(db: &Connection, fingerprint: &str, t: i64, ok: bool) {
    let _ = db.execute(
        "INSERT INTO node_hours (fingerprint, hour, ok, total) VALUES (?1, ?2, ?3, 1)
         ON CONFLICT(fingerprint, hour) DO UPDATE SET ok = ok + excluded.ok, total = total + 1",
        params![fingerprint, t / 3600, i64::from(ok)],
    );
}

/// Client HTTPS dont le nom est épinglé sur l'adresse vérifiée.
fn pinned_client(host: &str, addr: SocketAddr) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .resolve(host, addr)
        .redirect(reqwest::redirect::Policy::none())
        .http1_only()
        .timeout(PROBE_TIMEOUT)
        .build()
        .map_err(|e| e.to_string())
}

async fn well_known(host: &str, addr: SocketAddr) -> Result<serde_json::Value, String> {
    let resp = pinned_client(host, addr)?
        .get(format!("https://{host}/.well-known/mycel-node"))
        .send()
        .await
        .map_err(|_| "unreachable (ports 80 and 443 open? HTTPS certificate ready?)".to_string())?;
    if !resp.status().is_success() {
        return Err(format!("status {}", resp.status()));
    }
    let body = resp.bytes().await.map_err(|e| e.to_string())?;
    if body.len() > 4096 {
        return Err("answer too large".into());
    }
    serde_json::from_slice(&body).map_err(|_| "not JSON".to_string())
}

/// Le chemin du navigateur : WebSocket sur `/tor`, puis un ClientHello TLS envoyé au pont Tor
/// derrière. Toute réponse TLS (poignée de main ou alerte) prouve que le pont répond.
async fn probe_tunnel(host: &str, addr: SocketAddr) -> Result<(), String> {
    let key: [u8; 16] = rand_bytes();
    let resp = pinned_client(host, addr)?
        .get(format!("https://{host}/tor"))
        .header("Connection", "Upgrade")
        .header("Upgrade", "websocket")
        .header("Sec-WebSocket-Version", "13")
        .header(
            "Sec-WebSocket-Key",
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, key),
        )
        .send()
        .await
        .map_err(|_| "unreachable".to_string())?;
    if resp.status() != reqwest::StatusCode::SWITCHING_PROTOCOLS {
        return Err(format!("no WebSocket at /tor (status {})", resp.status()));
    }
    let mut ws = resp.upgrade().await.map_err(|e| e.to_string())?;
    tokio::time::timeout(PROBE_TIMEOUT, async {
        ws.write_all(&ws_frame(&client_hello())).await?;
        ws.flush().await?;
        let mut head = [0u8; 2];
        ws.read_exact(&mut head).await?;
        let opcode = head[0] & 0x0f;
        let len7 = head[1] & 0x7f;
        if len7 >= 126 {
            let mut ext = vec![0u8; if len7 == 126 { 2 } else { 8 }];
            ws.read_exact(&mut ext).await?;
        }
        let mut first = [0u8; 1];
        ws.read_exact(&mut first).await?;
        Ok::<_, std::io::Error>((opcode, first[0]))
    })
    .await
    .map_err(|_| "the Tor bridge did not answer in time".to_string())?
    .map_err(|_| "the tunnel closed without an answer from the Tor bridge".to_string())
    .and_then(|(opcode, first)| {
        // 0x16 : poignée de main TLS ; 0x15 : alerte TLS. Les deux viennent du pont.
        if opcode == 2 && (first == 0x16 || first == 0x15) {
            Ok(())
        } else {
            Err("the answer behind the tunnel is not TLS".into())
        }
    })
}

fn rand_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    let _ = getrandom::fill(&mut b);
    b
}

/// ClientHello TLS 1.2 minimal (ECDHE-RSA-AES128-GCM, AES128-GCM, P-256, RSA-SHA256).
fn client_hello() -> Vec<u8> {
    let mut body = vec![0x03, 0x03];
    body.extend_from_slice(&rand_bytes::<32>());
    body.push(0); // pas de session
    body.extend_from_slice(&[0x00, 0x04, 0xc0, 0x2f, 0x00, 0x9c]);
    body.extend_from_slice(&[0x01, 0x00]); // sans compression
    let ext: [u8; 22] = [
        0x00, 0x0a, 0x00, 0x04, 0x00, 0x02, 0x00, 0x17, // supported_groups : P-256
        0x00, 0x0b, 0x00, 0x02, 0x01, 0x00, // ec_point_formats
        0x00, 0x0d, 0x00, 0x04, 0x00, 0x02, 0x04, 0x01, // signature_algorithms
    ];
    body.extend_from_slice(&(ext.len() as u16).to_be_bytes());
    body.extend_from_slice(&ext);
    let mut hs = vec![0x01, 0x00];
    hs.extend_from_slice(&(body.len() as u16).to_be_bytes());
    hs.extend_from_slice(&body);
    let mut record = vec![0x16, 0x03, 0x01];
    record.extend_from_slice(&(hs.len() as u16).to_be_bytes());
    record.extend_from_slice(&hs);
    record
}

/// Trame WebSocket binaire, masquée (obligatoire côté client).
fn ws_frame(payload: &[u8]) -> Vec<u8> {
    let mask: [u8; 4] = rand_bytes();
    let mut f = vec![0x82];
    if payload.len() < 126 {
        f.push(0x80 | payload.len() as u8);
    } else {
        f.push(0x80 | 126);
        f.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    }
    f.extend_from_slice(&mask);
    f.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    f
}

/// Sonde tous les nœuds, sans fin.
pub async fn run(nodes: Arc<Nodes>) {
    use futures_util::StreamExt;
    loop {
        let all = nodes.all();
        futures_util::stream::iter(all)
            .for_each_concurrent(PROBE_PARALLEL, |(fp, bridge)| {
                let nodes = nodes.clone();
                async move {
                    let ok = nodes.probe(&bridge).await;
                    nodes.record(&fp, ok);
                }
            })
            .await;
        nodes.prune();
        tokio::time::sleep(PROBE_EVERY).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_addresses_are_checked() {
        assert_eq!(
            parse_bridge("wss://1-2-3-4.sslip.io/tor"),
            Ok("1-2-3-4.sslip.io".into())
        );
        assert_eq!(
            parse_bridge("wss://Node.Example.org/tor"),
            Ok("node.example.org".into())
        );
        for bad in [
            "https://node.example.org/tor",
            "wss://node.example.org/other",
            "wss://node.example.org:8443/tor",
            "wss://user@node.example.org/tor",
            "wss://127.0.0.1/tor",
            "wss://[::1]/tor",
            "wss://localhost/tor",
            "wss://2130706433/tor",
            "wss://node.example.org/tor?x=1",
        ] {
            assert!(parse_bridge(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn private_addresses_are_refused() {
        for ip in [
            "10.0.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "192.168.1.1",
            "100.64.0.1",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:10.0.0.1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.1.1.1", "51.38.0.1", "2a01:4f8::1"] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn client_hello_is_well_formed() {
        let h = client_hello();
        assert_eq!(h[0], 0x16);
        assert_eq!(u16::from_be_bytes([h[3], h[4]]) as usize, h.len() - 5);
        assert_eq!(h[5], 0x01);
        let f = ws_frame(&h);
        assert_eq!(f[0], 0x82);
        assert_eq!(f[1], 0x80 | h.len() as u8);
    }

    #[tokio::test]
    async fn registration_needs_the_wallet_signature() {
        use alloy::signers::{SignerSync, local::PrivateKeySigner};
        let nodes = Nodes::in_memory();
        let signer = PrivateKeySigner::random();
        let wallet = format!("{:#x}", signer.address());
        let fp = "A".repeat(40);
        let bridge = "wss://node.invalid/tor";
        let issued = now();
        let other = PrivateKeySigner::random();
        let sig = other
            .sign_message_sync(registration_message(bridge, &fp, &wallet, issued).as_bytes())
            .unwrap();
        let req = Registration {
            bridge: bridge.into(),
            fingerprint: fp.clone(),
            wallet: wallet.clone(),
            issued,
            signature: sig.to_string(),
        };
        assert_eq!(nodes.register(&req).await.unwrap_err().0, 403);
        // Bonne signature, mais un message trop ancien.
        let old = issued - 2 * SIGNED_FOR;
        let sig = signer
            .sign_message_sync(registration_message(bridge, &fp, &wallet, old).as_bytes())
            .unwrap();
        let req = Registration {
            issued: old,
            signature: sig.to_string(),
            ..req
        };
        assert_eq!(nodes.register(&req).await.unwrap_err().0, 400);
        // Bonne signature, à jour : le nœud doit encore répondre (ici, nom inexistant).
        let sig = signer
            .sign_message_sync(registration_message(bridge, &fp, &wallet, issued).as_bytes())
            .unwrap();
        let req = Registration {
            issued,
            signature: sig.to_string(),
            ..req
        };
        assert_eq!(nodes.register(&req).await.unwrap_err().0, 422);
        assert!(nodes.stats(&wallet).is_empty());
        // Empreinte déjà tenue par un pont en ligne ailleurs : refusée avant toute sonde.
        nodes
            .db
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO nodes (fingerprint, wallet, bridge, registered_at, last_ok, up)
                 VALUES (?1, '0xvictim', 'wss://victim.example.org/tor', ?2, ?2, 1)",
                params![fp, now()],
            )
            .unwrap();
        assert_eq!(nodes.register(&req).await.unwrap_err().0, 409);
    }

    #[test]
    fn uptime_and_bridges_follow_probes() {
        let nodes = Nodes::in_memory();
        {
            let db = nodes.db.lock().unwrap();
            db.execute(
                "INSERT INTO nodes (fingerprint, wallet, bridge, registered_at) VALUES ('F1', '0xabc', 'wss://a.example.org/tor', 0)",
                [],
            )
            .unwrap();
        }
        assert!(nodes.bridges().is_empty());
        nodes.record("F1", true);
        assert_eq!(nodes.bridges().len(), 1);
        nodes.record("F1", false);
        assert!(nodes.bridges().is_empty());
        let s = &nodes.stats("0xABC")[0];
        assert!(!s.online);
        assert_eq!(s.uptime_24h, Some(0.5));
        assert_eq!(s.host, "a.example.org");
    }
}
