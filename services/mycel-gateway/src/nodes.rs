//! Nœuds Mycel : des portes d'entrée dans le réseau Tor tenues par des volontaires. Le
//! navigateur ouvre un WebSocket vers un nœud, qui le relaie vers un relais de garde Tor choisi
//! par le navigateur (le TLS du lien Tor passe à l'intérieur : le nœud ne voit rien du contenu).
//!
//! - Enregistrement : l'opérateur signe un message avec son portefeuille (`personal_sign`), et
//!   son nœud sert `/.well-known/mycel-node` avec le même portefeuille et le même identifiant :
//!   l'adresse est bien la sienne (sinon on pourrait enregistrer le nœud d'un autre).
//! - Sondes : toutes les [`PROBE_EVERY`], chaque nœud est joint comme le ferait le navigateur
//!   (WebSocket sur `/tor?relay=…` vers un vrai relais de garde), et le relais doit répondre en
//!   TLS. Les compteurs de trafic annoncés par le nœud sont relevés au passage (déclaratifs).
//! - L'application reçoit quelques nœuds en ligne au hasard ([`Nodes::bridges`]).
//! - Mesures par heure : sondes réussies, connexions et octets.
//! - Récompenses ([`Nodes::close_weeks`]) : chaque semaine (lundi 00:00 UTC), la cagnotte des
//!   mineurs (25 % de la marge de Mycel, voir `billing`) est répartie entre les portefeuilles
//!   selon leur score : sondes réussies (mesurées par Mycel), une seule part par adresse IP,
//!   et un bonus de trafic plafonné (le trafic est annoncé par le nœud, pas vérifiable). La
//!   répartition est publiée avec une racine de Merkle (feuilles au format OpenZeppelin) : elle
//!   sert au paiement en jeton et au reversement des frais du jeton.
//!
//! Sondes protégées contre la redirection vers le réseau interne : le nom est résolu ici, toutes
//! ses adresses doivent être publiques, et la connexion part vers l'adresse vérifiée.

use std::io::Read;
use std::net::{IpAddr, SocketAddr, SocketAddrV4};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Adresse enregistrée des nœuds en mode WebRTC (ils ne reçoivent pas de connexions : le
/// navigateur passe par la mise en relation de Mycel, voir `rtc`).
pub const WEBRTC: &str = "webrtc";

/// Intervalle entre deux sondes d'un nœud.
pub const PROBE_EVERY: Duration = Duration::from_secs(10 * 60);
const PROBE_TIMEOUT: Duration = Duration::from_secs(12);
/// Sondes simultanées au plus.
const PROBE_PARALLEL: usize = 16;
/// Un message signé reste valable une heure.
const SIGNED_FOR: i64 = 3600;
const MAX_NODES_PER_WALLET: i64 = 50;
const MAX_NODES: i64 = 20_000;
/// Nœuds donnés à l'application à chaque demande.
const BRIDGES_GIVEN: usize = 8;
/// En ligne : la dernière sonde a réussi, et elle date de moins de ceci.
const ONLINE_WITHIN: i64 = 30 * 60;
/// Nœud retiré après tant de jours sans une sonde réussie.
const FORGET_AFTER_DAYS: i64 = 30;
const HOURS_KEPT: i64 = 90 * 24;
/// Bonus de trafic au plus (+25 % du score), pour un nœud qui relaie autant que la moyenne.
const TRAFFIC_BONUS: f64 = 0.25;
/// En dessous, le montant dû est reporté à la semaine suivante au moment du paiement.
pub const MIN_PAYOUT_USD: f64 = 5.0;

/// Nœud vérifié à l'enregistrement : adresse IP vue, compteurs annoncés (connexions, octets).
type Checked = (Option<String>, (i64, i64));

/// Identifiant, adresse, enregistrement, dernière sonde, dernière réussie, dernière sonde réussie ?
type NodeRow = (String, String, i64, Option<i64>, Option<i64>, bool);

pub struct Nodes {
    db: Mutex<Connection>,
    /// Relais de garde de la carte du réseau Tor (pour les sondes).
    guards: Mutex<Vec<SocketAddrV4>>,
    /// Sondes vers des adresses privées permises (essais locaux seulement).
    allow_private: bool,
    /// Registre des soldes : la cagnotte des mineurs par jour.
    ledger: std::sync::OnceLock<Arc<crate::billing::Ledger>>,
    /// Mise en relation WebRTC : présence et compteurs des nœuds de ce mode.
    broker: std::sync::OnceLock<Arc<crate::rtc::Broker>>,
    /// Portefeuilles exclus des récompenses (nœuds de Mycel) : leurs nœuds servent les
    /// utilisateurs et comptent dans les mesures, mais leur part va aux autres mineurs.
    excluded: Mutex<std::collections::HashSet<String>>,
}

#[derive(Deserialize)]
pub struct Registration {
    /// Adresse du nœud : wss://nom/tor
    pub url: String,
    /// Identifiant du nœud (40 caractères hexadécimaux).
    pub node: String,
    pub wallet: String,
    pub issued: i64,
    pub signature: String,
    /// Empreinte (SHA-256, hex) du secret du nœud : il s'en sert pour demander du travail en
    /// mode WebRTC. Obligatoire pour l'adresse [`WEBRTC`].
    #[serde(default)]
    pub secret_hash: Option<String>,
}

#[derive(Serialize)]
pub struct Bridge {
    pub url: String,
}

#[derive(Serialize)]
pub struct NodeStats {
    pub node: String,
    pub host: String,
    pub online: bool,
    pub registered_at: i64,
    pub last_check: Option<i64>,
    pub last_ok: Option<i64>,
    pub uptime_24h: Option<f64>,
    pub uptime_7d: Option<f64>,
    pub uptime_30d: Option<f64>,
    /// Connexions et octets relayés sur 24 h, annoncés par le nœud.
    pub connections_24h: i64,
    pub bytes_24h: i64,
    /// Part du nœud dans les sondes réussies de tout le réseau sur 7 jours.
    pub share_7d: Option<f64>,
}

/// Le message que l'opérateur signe (construit à l'identique par l'onglet Mining de l'app).
pub fn registration_message(url: &str, node: &str, wallet: &str, issued: i64) -> String {
    format!("Mycel node registration\nurl: {url}\nnode: {node}\nwallet: {wallet}\nissued: {issued}")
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
        .ok_or("the node address must start with wss://")?;
    let host = rest
        .strip_suffix("/tor")
        .ok_or("the node address must end with /tor")?;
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
        Err("invalid node host name")
    }
}

pub fn parse_node_id(id: &str) -> Result<String, &'static str> {
    let id = id.trim().to_ascii_uppercase();
    if id.len() == 40 && id.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(id)
    } else {
        Err("the node id must be 40 hexadecimal characters")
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

/// Relais de garde (Guard, Running, Valid) d'une carte du réseau Tor.
pub fn guards_from_consensus(text: &str) -> Vec<SocketAddrV4> {
    let mut out = Vec::new();
    let mut current: Option<SocketAddrV4> = None;
    for line in text.lines() {
        if let Some(r) = line.strip_prefix("r ") {
            let f: Vec<&str> = r.split(' ').collect();
            current = (f.len() >= 7)
                .then(|| Some(SocketAddrV4::new(f[4].parse().ok()?, f[5].parse().ok()?)))
                .flatten();
        } else if let Some(s) = line.strip_prefix("s ")
            && let Some(addr) = current.take()
        {
            let flags: Vec<&str> = s.split(' ').collect();
            if ["Guard", "Running", "Valid"]
                .iter()
                .all(|f| flags.contains(f))
            {
                out.push(addr);
            }
        }
    }
    out
}

impl Nodes {
    pub fn open(path: &Path, allow_private: bool) -> rusqlite::Result<Arc<Self>> {
        let db = Connection::open(path)?;
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE IF NOT EXISTS nodes (
                 node          TEXT PRIMARY KEY,
                 wallet        TEXT NOT NULL,
                 url           TEXT NOT NULL,
                 registered_at INTEGER NOT NULL,
                 last_check    INTEGER,
                 last_ok       INTEGER,
                 -- Résultat de la dernière sonde (1 : réussie).
                 up            INTEGER NOT NULL DEFAULT 0,
                 -- Derniers compteurs annoncés par le nœud (pour les écarts par heure).
                 seen_connections INTEGER NOT NULL DEFAULT 0,
                 seen_bytes       INTEGER NOT NULL DEFAULT 0,
                 -- Adresse IP vue à la dernière sonde (une seule part par adresse).
                 ip            TEXT,
                 -- Empreinte du secret du nœud (mode WebRTC).
                 secret_hash   TEXT
             );
             CREATE INDEX IF NOT EXISTS nodes_wallet ON nodes(wallet);
             CREATE TABLE IF NOT EXISTS node_hours (
                 node        TEXT NOT NULL,
                 hour        INTEGER NOT NULL,
                 ok          INTEGER NOT NULL,
                 total       INTEGER NOT NULL,
                 connections INTEGER NOT NULL DEFAULT 0,
                 bytes       INTEGER NOT NULL DEFAULT 0,
                 PRIMARY KEY (node, hour)
             );
             -- Semaines closes : cagnotte, racine de Merkle, reste reporté (personne en ligne).
             CREATE TABLE IF NOT EXISTS rewards (
                 week        INTEGER PRIMARY KEY,
                 pool        INTEGER NOT NULL,
                 total_score REAL NOT NULL,
                 root        TEXT,
                 carry_out   INTEGER NOT NULL DEFAULT 0,
                 closed_at   INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS reward_shares (
                 week      INTEGER NOT NULL,
                 wallet    TEXT NOT NULL,
                 score     REAL NOT NULL,
                 share_ppm INTEGER NOT NULL,
                 usdc      INTEGER NOT NULL,
                 PRIMARY KEY (week, wallet)
             );",
        )?;
        // Bases créées avant le mode WebRTC.
        let _ = db.execute("ALTER TABLE nodes ADD COLUMN secret_hash TEXT", []);
        Ok(Arc::new(Self {
            db: Mutex::new(db),
            guards: Mutex::new(Vec::new()),
            allow_private,
            ledger: std::sync::OnceLock::new(),
            broker: std::sync::OnceLock::new(),
            excluded: Mutex::new(Default::default()),
        }))
    }

    /// Portefeuilles exclus des récompenses (MYCEL_REWARD_EXCLUDE, séparés par des virgules).
    pub fn set_excluded(&self, wallets: &str) {
        if let Ok(mut set) = self.excluded.lock() {
            *set = wallets
                .split(',')
                .map(|w| w.trim().to_ascii_lowercase())
                .filter(|w| w.len() == 42 && w.starts_with("0x"))
                .collect();
        }
    }

    fn excluded(&self) -> std::collections::HashSet<String> {
        self.excluded.lock().map(|s| s.clone()).unwrap_or_default()
    }

    /// Branche la mise en relation WebRTC (présence des nœuds).
    pub fn set_broker(&self, broker: Arc<crate::rtc::Broker>) {
        let _ = self.broker.set(broker);
    }

    /// Empreinte du secret enregistrée pour ce nœud.
    pub fn secret_hash_of(&self, node: &str) -> Option<String> {
        let db = self.db.lock().ok()?;
        db.query_row(
            "SELECT secret_hash FROM nodes WHERE node = ?1",
            params![node],
            |r| r.get::<_, Option<String>>(0),
        )
        .ok()
        .flatten()
    }

    /// Nœuds enregistrés qui peuvent servir en WebRTC (ils ont un secret).
    pub fn rtc_nodes(&self) -> Vec<String> {
        let Ok(db) = self.db.lock() else {
            return Vec::new();
        };
        let Ok(mut stmt) = db.prepare("SELECT node FROM nodes WHERE secret_hash IS NOT NULL")
        else {
            return Vec::new();
        };
        stmt.query_map([], |r| r.get(0))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    /// Branche le registre des soldes (cagnotte des mineurs).
    pub fn set_ledger(&self, ledger: Arc<crate::billing::Ledger>) {
        let _ = self.ledger.set(ledger);
    }

    #[cfg(test)]
    fn in_memory() -> Arc<Self> {
        Self::open(Path::new(":memory:"), true).unwrap()
    }

    /// Un relais de garde au hasard, pour une sonde.
    fn some_guard(&self) -> Option<SocketAddrV4> {
        let guards = self.guards.lock().ok()?;
        if guards.is_empty() {
            return None;
        }
        let i = u64::from_le_bytes(rand_bytes()) as usize % guards.len();
        Some(guards[i])
    }

    /// Enregistre (ou met à jour) un nœud dont l'opérateur a prouvé qu'il le tient.
    pub async fn register(&self, req: &Registration) -> Result<(), (u16, String)> {
        let bad = |m: &str| (400u16, m.to_string());
        let webrtc = req.url == WEBRTC;
        let host = if webrtc {
            String::new()
        } else {
            parse_bridge(&req.url).map_err(bad)?
        };
        let node = parse_node_id(&req.node).map_err(bad)?;
        let secret_hash = match &req.secret_hash {
            Some(h) if h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()) => {
                Some(h.to_ascii_lowercase())
            }
            Some(_) => return Err(bad("invalid secret hash")),
            None if webrtc => return Err(bad("a WebRTC node needs its secret hash")),
            None => None,
        };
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
        let message = registration_message(&req.url, &node, &wallet_hex, req.issued);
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
                    "SELECT (SELECT COUNT(*) FROM nodes WHERE wallet = ?1 AND node != ?2),
                            (SELECT COUNT(*) FROM nodes)",
                    params![wallet_hex, node],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(|_| (500, "database error".into()))?;
            if mine >= MAX_NODES_PER_WALLET || all >= MAX_NODES {
                return Err((429, "too many nodes registered".into()));
            }
            // Un nœud déjà enregistré avec un autre secret n'est pas repris.
            let previous: Option<String> = db
                .query_row(
                    "SELECT secret_hash FROM nodes WHERE node = ?1",
                    params![node],
                    |r| r.get::<_, Option<String>>(0),
                )
                .ok()
                .flatten();
            if previous.is_some() && secret_hash.is_some() && previous != secret_hash {
                return Err((
                    409,
                    "this node is already registered with another secret".into(),
                ));
            }
            // Une adresse déjà tenue par un autre nœud en ligne n'est pas reprise (sauf si
            // l'ancien ne répond plus depuis un jour). Tous les nœuds WebRTC partagent la leur.
            let taken: bool = !webrtc
                && db
                    .prepare(
                        "SELECT 1 FROM nodes WHERE url = ?1 AND node != ?2
                     AND COALESCE(last_ok, registered_at) >= ?3",
                    )
                    .and_then(|mut s| s.exists(params![req.url, node, now() - 86_400]))
                    .map_err(|_| (500, "database error".into()))?;
            if taken {
                return Err((409, "this address is already used by another node".into()));
            }
        }
        let (ip, counters) = if webrtc {
            self.check_webrtc(&node, secret_hash.as_deref().unwrap_or(""))?
        } else {
            self.check_direct(&host, &node, &wallet_hex).await?
        };
        let t = now();
        let db = self.db.lock().map_err(|_| (500, "database error".into()))?;
        db.execute(
            "INSERT INTO nodes (node, wallet, url, registered_at, last_check, last_ok, up,
                                seen_connections, seen_bytes, ip, secret_hash)
             VALUES (?1, ?2, ?3, ?4, ?4, ?4, 1, ?5, ?6, ?7, ?8)
             ON CONFLICT(node) DO UPDATE SET
                 wallet = excluded.wallet, url = excluded.url, ip = excluded.ip,
                 secret_hash = COALESCE(excluded.secret_hash, nodes.secret_hash),
                 last_check = excluded.last_check, last_ok = excluded.last_ok, up = 1",
            params![
                node,
                wallet_hex,
                req.url,
                t,
                counters.0,
                counters.1,
                ip,
                secret_hash
            ],
        )
        .map_err(|_| (500, "database error".into()))?;
        record_hour(&db, &node, t, true, 0, 0);
        Ok(())
    }

    /// Mode WebRTC : le nœud doit être en train de demander du travail avec ce secret.
    fn check_webrtc(&self, node: &str, hash: &str) -> Result<Checked, (u16, String)> {
        let broker = self
            .broker
            .get()
            .ok_or((503, "WebRTC nodes are not available".into()))?;
        if !broker.present_with(node, hash) {
            return Err((
                422,
                "the node is not connected to Mycel yet: keep it running and try again in a minute"
                    .into(),
            ));
        }
        let (_, ip, counters) = broker.presence(node).unwrap_or((true, None, None));
        Ok((ip, counters.unwrap_or((0, 0))))
    }

    /// Mode direct : le nœud répond à son adresse, annonce le même portefeuille et le même
    /// identifiant, et relaie vers un relais de garde Tor.
    async fn check_direct(
        &self,
        host: &str,
        node: &str,
        wallet_hex: &str,
    ) -> Result<Checked, (u16, String)> {
        let addr = self.resolve(host).await.map_err(|e| (422, e))?;
        let claim = well_known(host, addr).await.map_err(|e| {
            (
                422,
                format!("the node did not answer at https://{host}/.well-known/mycel-node: {e}"),
            )
        })?;
        let claimed_wallet = claim["wallet"].as_str().unwrap_or("").to_ascii_lowercase();
        let claimed_node = claim["node"].as_str().unwrap_or("").to_ascii_uppercase();
        if claimed_wallet != wallet_hex || claimed_node != node {
            return Err((
                422,
                "the node announces another wallet or id than the signed message".into(),
            ));
        }
        let guard = self.some_guard().ok_or((
            503,
            "the Tor network map is not loaded yet: try again in a minute".into(),
        ))?;
        probe_tunnel(host, addr, guard)
            .await
            .map_err(|e| (422, format!("the node did not relay to Tor: {e}")))?;
        Ok((
            Some(addr.ip().to_string()),
            (counter(&claim, "connections"), counter(&claim, "bytes")),
        ))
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

    /// Quelques nœuds en ligne, au hasard.
    pub fn bridges(&self) -> Vec<Bridge> {
        let Ok(db) = self.db.lock() else {
            return Vec::new();
        };
        let Ok(mut stmt) = db.prepare(
            "SELECT url FROM nodes WHERE up = 1 AND last_check >= ?1 AND url LIKE 'wss://%'
             ORDER BY random() LIMIT ?2",
        ) else {
            return Vec::new();
        };
        stmt.query_map(params![now() - ONLINE_WITHIN, BRIDGES_GIVEN as i64], |r| {
            Ok(Bridge { url: r.get(0)? })
        })
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
    }

    /// Nœuds d'un portefeuille et leurs mesures.
    pub fn stats(&self, wallet: &str) -> Vec<NodeStats> {
        let Ok(db) = self.db.lock() else {
            return Vec::new();
        };
        let t = now();
        let hour = t / 3600;
        let Ok(mut stmt) = db.prepare(
            "SELECT node, url, registered_at, last_check, last_ok, up FROM nodes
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
        let sums = |node: &str, hours: i64| -> (i64, i64, i64, i64) {
            db.query_row(
                "SELECT COALESCE(SUM(ok), 0), COALESCE(SUM(total), 0),
                        COALESCE(SUM(connections), 0), COALESCE(SUM(bytes), 0)
                 FROM node_hours WHERE node = ?1 AND hour > ?2",
                params![node, hour - hours],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap_or((0, 0, 0, 0))
        };
        let network_ok_7d: i64 = db
            .query_row(
                "SELECT COALESCE(SUM(ok), 0) FROM node_hours WHERE hour > ?1",
                params![hour - 24 * 7],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let ratio =
            |(ok, total, _, _): (i64, i64, i64, i64)| (total > 0).then(|| ok as f64 / total as f64);
        rows.into_iter()
            .map(|(node, url, registered_at, last_check, last_ok, up)| {
                let day = sums(&node, 24);
                let week = sums(&node, 24 * 7);
                NodeStats {
                    host: if url == WEBRTC {
                        "WebRTC".into()
                    } else {
                        parse_bridge(&url).unwrap_or_default()
                    },
                    online: up && last_check.is_some_and(|c| c >= t - ONLINE_WITHIN),
                    uptime_24h: ratio(day),
                    uptime_7d: ratio(week),
                    uptime_30d: ratio(sums(&node, 24 * 30)),
                    connections_24h: day.2,
                    bytes_24h: day.3,
                    share_7d: (network_ok_7d > 0).then(|| week.0 as f64 / network_ok_7d as f64),
                    node,
                    registered_at,
                    last_check,
                    last_ok,
                }
            })
            .collect()
    }

    /// Nœuds en ligne, nœuds enregistrés, opérateurs, trafic annoncé sur 24 h.
    pub fn summary(&self) -> serde_json::Value {
        let Ok(db) = self.db.lock() else {
            return serde_json::json!({});
        };
        let t = now();
        let (online, total, operators): (i64, i64, i64) = db
            .query_row(
                "SELECT
                    (SELECT COUNT(*) FROM nodes WHERE up = 1 AND last_check >= ?1),
                    (SELECT COUNT(*) FROM nodes),
                    (SELECT COUNT(DISTINCT wallet) FROM nodes)",
                params![t - ONLINE_WITHIN],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap_or((0, 0, 0));
        let connections: i64 = db
            .query_row(
                "SELECT COALESCE(SUM(connections), 0) FROM node_hours WHERE hour > ?1",
                params![t / 3600 - 24],
                |r| r.get(0),
            )
            .unwrap_or(0);
        serde_json::json!({
            "online": online,
            "registered": total,
            "operators": operators,
            "connections_24h": connections,
        })
    }

    fn all(&self) -> Vec<(String, String)> {
        let Ok(db) = self.db.lock() else {
            return Vec::new();
        };
        let Ok(mut stmt) = db.prepare("SELECT node, url FROM nodes") else {
            return Vec::new();
        };
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    /// Résultat d'une sonde, et trafic annoncé depuis la précédente.
    fn record(&self, node: &str, ok: bool, counters: Option<(i64, i64)>, ip: Option<String>) {
        let Ok(db) = self.db.lock() else { return };
        let t = now();
        let (mut connections, mut bytes) = (0, 0);
        if let Some((c, b)) = counters {
            let (seen_c, seen_b): (i64, i64) = db
                .query_row(
                    "SELECT seen_connections, seen_bytes FROM nodes WHERE node = ?1",
                    params![node],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap_or((0, 0));
            // Compteurs remis à zéro (nœud redémarré) : tout ce qui est annoncé est nouveau.
            connections = if c >= seen_c { c - seen_c } else { c };
            bytes = if b >= seen_b { b - seen_b } else { b };
            let _ = db.execute(
                "UPDATE nodes SET seen_connections = ?2, seen_bytes = ?3 WHERE node = ?1",
                params![node, c, b],
            );
        }
        let _ = db.execute(
            "UPDATE nodes SET last_check = ?2, up = ?3,
                 last_ok = CASE WHEN ?3 THEN ?2 ELSE last_ok END,
                 ip = COALESCE(?4, ip)
             WHERE node = ?1",
            params![node, t, ok, ip],
        );
        record_hour(&db, node, t, ok, connections, bytes);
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
                OR node NOT IN (SELECT node FROM nodes)",
            params![t / 3600 - HOURS_KEPT],
        );
    }

    /// Une sonde : le nœud répond-il, relaie-t-il vers Tor ? Avec ses compteurs annoncés.
    async fn probe(&self, node: &str, url: &str) -> (bool, Option<(i64, i64)>, Option<String>) {
        let Ok(host) = parse_bridge(url) else {
            return (false, None, None);
        };
        let Ok(addr) = self.resolve(&host).await else {
            return (false, None, None);
        };
        let ip = Some(addr.ip().to_string());
        let counters = match well_known(&host, addr).await {
            Ok(claim)
                if claim["node"]
                    .as_str()
                    .map(str::to_ascii_uppercase)
                    .as_deref()
                    == Some(node) =>
            {
                Some((counter(&claim, "connections"), counter(&claim, "bytes")))
            }
            // Un autre nœud répond à cette adresse : pas celui-ci.
            _ => return (false, None, ip),
        };
        let Some(guard) = self.some_guard() else {
            return (false, counters, ip);
        };
        (probe_tunnel(&host, addr, guard).await.is_ok(), counters, ip)
    }

    // ------------------------------------------------------------------------------------
    // Récompenses

    fn pool(&self, week: i64, until: i64) -> i64 {
        let Some(ledger) = self.ledger.get() else {
            return 0;
        };
        let from_day = (week_start(week) / 86_400).max(0) as u64;
        let to_day = (until / 86_400).max(0) as u64;
        ledger.miners_pool(from_day, to_day)
    }

    /// Reste reporté par la dernière semaine close (personne en ligne cette semaine-là).
    fn carry_in(db: &Connection, week: i64) -> i64 {
        db.query_row(
            "SELECT carry_out FROM rewards WHERE week = ?1",
            params![week - 1],
            |r| r.get(0),
        )
        .unwrap_or(0)
    }

    /// Clôt les semaines terminées : répartition de la cagnotte, racine de Merkle.
    pub fn close_weeks(&self) {
        let current = week_of(now());
        let first = {
            let Ok(db) = self.db.lock() else { return };
            let last: Option<i64> = db
                .query_row("SELECT MAX(week) FROM rewards", [], |r| r.get(0))
                .unwrap_or(None);
            match last {
                Some(w) => w + 1,
                None => {
                    let first_hour: Option<i64> = db
                        .query_row("SELECT MIN(hour) FROM node_hours", [], |r| r.get(0))
                        .unwrap_or(None);
                    match first_hour {
                        Some(h) => week_of(h * 3600),
                        None => return,
                    }
                }
            }
        };
        for week in first..current {
            // Cagnotte lue hors du verrou des nœuds (autre base).
            let pool_week = self.pool(week, week_start(week + 1));
            let Ok(mut db) = self.db.lock() else { return };
            let pool = pool_week + Self::carry_in(&db, week);
            let scores = wallet_scores(
                &db,
                week_start(week) / 3600,
                week_start(week + 1) / 3600,
                &self.excluded(),
            );
            let total: f64 = scores.iter().map(|(_, s)| s).sum();
            let Ok(tx) = db.transaction() else { return };
            if total <= 0.0 {
                let _ = tx.execute(
                    "INSERT OR IGNORE INTO rewards (week, pool, total_score, root, carry_out, closed_at)
                     VALUES (?1, ?2, 0, NULL, ?2, ?3)",
                    params![week, pool, now()],
                );
            } else {
                let shares = split_pool(&scores, pool);
                for s in &shares {
                    let _ = tx.execute(
                        "INSERT OR IGNORE INTO reward_shares (week, wallet, score, share_ppm, usdc)
                         VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![week, s.wallet, s.score, s.share_ppm as i64, s.usdc],
                    );
                }
                let root = hex::encode(merkle(&shares).0);
                let _ = tx.execute(
                    "INSERT OR IGNORE INTO rewards (week, pool, total_score, root, carry_out, closed_at)
                     VALUES (?1, ?2, ?3, ?4, 0, ?5)",
                    params![week, pool, total, format!("0x{root}"), now()],
                );
            }
            let _ = tx.commit();
        }
    }

    /// Semaine en cours (estimation) et semaines closes : vue publique.
    pub fn rewards_overview(&self) -> serde_json::Value {
        let t = now();
        let week = week_of(t);
        let pool_week = self.pool(week, t + 86_400);
        let Ok(db) = self.db.lock() else {
            return serde_json::json!({});
        };
        let pool = pool_week + Self::carry_in(&db, week);
        let weeks: Vec<serde_json::Value> = db
            .prepare(
                "SELECT r.week, r.pool, r.root, r.carry_out,
                        (SELECT COUNT(*) FROM reward_shares s WHERE s.week = r.week)
                 FROM rewards r ORDER BY r.week DESC LIMIT 52",
            )
            .and_then(|mut s| {
                s.query_map([], |r| {
                    let week: i64 = r.get(0)?;
                    Ok(serde_json::json!({
                        "week": week,
                        "start": week_start(week),
                        "pool_usd": crate::billing::nano_to_usd(r.get(1)?),
                        "root": r.get::<_, Option<String>>(2)?,
                        "carried_usd": crate::billing::nano_to_usd(r.get(3)?),
                        "wallets": r.get::<_, i64>(4)?,
                    }))
                })
                .map(|rows| rows.flatten().collect())
            })
            .unwrap_or_default();
        serde_json::json!({
            "share_of_margin": crate::billing::MINER_SHARE_BPS as f64 / 10_000.0,
            "min_payout_usd": MIN_PAYOUT_USD,
            "current": {
                "week": week,
                "start": week_start(week),
                "end": week_start(week + 1),
                "pool_usd": crate::billing::nano_to_usd(pool),
            },
            "weeks": weeks,
        })
    }

    /// Répartition complète d'une semaine close, avec les preuves de Merkle.
    pub fn rewards_week(&self, week: i64) -> Option<serde_json::Value> {
        let db = self.db.lock().ok()?;
        let (pool, root): (i64, Option<String>) = db
            .query_row(
                "SELECT pool, root FROM rewards WHERE week = ?1",
                params![week],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok()?;
        let shares: Vec<Share> = db
            .prepare("SELECT wallet, score, share_ppm, usdc FROM reward_shares WHERE week = ?1")
            .and_then(|mut s| {
                s.query_map(params![week], |r| {
                    Ok(Share {
                        wallet: r.get(0)?,
                        score: r.get(1)?,
                        share_ppm: r.get::<_, i64>(2)? as u64,
                        usdc: r.get(3)?,
                    })
                })
                .map(|rows| rows.flatten().collect())
            })
            .unwrap_or_default();
        let (_, proofs) = merkle(&shares);
        let list: Vec<serde_json::Value> = shares
            .iter()
            .zip(proofs)
            .map(|(s, proof)| {
                serde_json::json!({
                    "wallet": s.wallet,
                    "share_ppm": s.share_ppm,
                    "usdc": crate::billing::nano_to_usd(s.usdc),
                    "proof": proof.iter().map(|h| format!("0x{}", hex::encode(h))).collect::<Vec<_>>(),
                })
            })
            .collect();
        Some(serde_json::json!({
            "week": week,
            "start": week_start(week),
            "end": week_start(week + 1),
            "pool_usd": crate::billing::nano_to_usd(pool),
            "root": root,
            "leaf": "keccak256(bytes.concat(keccak256(abi.encode(address wallet, uint256 share_ppm))))",
            "shares": list,
        }))
    }

    /// Récompenses d'un portefeuille : estimation de la semaine, total gagné, historique.
    pub fn wallet_rewards(&self, wallet: &str) -> serde_json::Value {
        let wallet = wallet.to_ascii_lowercase();
        let t = now();
        let week = week_of(t);
        let pool_week = self.pool(week, t + 86_400);
        let Ok(db) = self.db.lock() else {
            return serde_json::json!({});
        };
        let pool = pool_week + Self::carry_in(&db, week);
        let excluded = self.excluded();
        let scores = wallet_scores(&db, week_start(week) / 3600, t / 3600 + 1, &excluded);
        let total: f64 = scores.iter().map(|(_, s)| s).sum();
        let mine = scores
            .iter()
            .find(|(w, _)| *w == wallet)
            .map(|(_, s)| *s)
            .unwrap_or(0.0);
        let share = if total > 0.0 { mine / total } else { 0.0 };
        let history: Vec<(i64, i64, i64)> = db
            .prepare(
                "SELECT week, share_ppm, usdc FROM reward_shares WHERE wallet = ?1
                 ORDER BY week DESC LIMIT 52",
            )
            .and_then(|mut s| {
                s.query_map(params![wallet], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .map(|rows| rows.flatten().collect())
            })
            .unwrap_or_default();
        let earned: i64 = history.iter().map(|(_, _, u)| u).sum();
        serde_json::json!({
            "current": {
                "week": week,
                "end": week_start(week + 1),
                "pool_usd": crate::billing::nano_to_usd(pool),
                "share": share,
                "estimate_usd": crate::billing::nano_to_usd((pool as f64 * share) as i64),
            },
            "earned_usd": crate::billing::nano_to_usd(earned),
            // Le jeton n'est pas encore lancé : rien n'a été versé.
            "paid_usd": 0.0,
            "pending_usd": crate::billing::nano_to_usd(earned),
            "min_payout_usd": MIN_PAYOUT_USD,
            // Nœud de Mycel : pas de part de la cagnotte.
            "excluded": excluded.contains(&wallet),
            "history": history.iter().map(|(w, ppm, usdc)| serde_json::json!({
                "week": w,
                "start": week_start(*w),
                "share": *ppm as f64 / 1e6,
                "usd": crate::billing::nano_to_usd(*usdc),
            })).collect::<Vec<_>>(),
        })
    }
}

/// Semaine de paiement : du lundi 00:00 UTC au lundi suivant (le 1er janvier 1970 était un
/// jeudi, d'où le décalage de 3 jours).
pub fn week_of(t: i64) -> i64 {
    (t.div_euclid(86_400) + 3).div_euclid(7)
}

pub fn week_start(week: i64) -> i64 {
    (week * 7 - 3) * 86_400
}

/// Score de chaque portefeuille sur les heures `[from_hour, to_hour)` : sondes réussies, une
/// seule part par adresse IP (le nœud qui a le plus de sondes réussies), et un bonus de trafic
/// plafonné à [`TRAFFIC_BONUS`] (trafic annoncé, comparé à la moyenne des nœuds retenus).
fn wallet_scores(
    db: &Connection,
    from_hour: i64,
    to_hour: i64,
    excluded: &std::collections::HashSet<String>,
) -> Vec<(String, f64)> {
    let rows: Vec<(String, String, Option<String>, i64, i64)> = db
        .prepare(
            "SELECT n.node, n.wallet, n.ip, SUM(h.ok), SUM(h.connections)
             FROM node_hours h JOIN nodes n ON n.node = h.node
             WHERE h.hour >= ?1 AND h.hour < ?2
             GROUP BY n.node",
        )
        .and_then(|mut s| {
            s.query_map(params![from_hour, to_hour], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .map(|rows| rows.flatten().collect())
        })
        .unwrap_or_default();
    let mut by_ip: std::collections::HashMap<String, (String, i64, i64)> = Default::default();
    for (node, wallet, ip, ok, connections) in rows {
        // Exclu avant le choix par adresse : il ne prend pas la place d'un mineur sur la même IP.
        if ok <= 0 || excluded.contains(&wallet.to_ascii_lowercase()) {
            continue;
        }
        let key = ip.unwrap_or_else(|| format!("node:{node}"));
        let keep = by_ip.get(&key).is_none_or(|(_, best, _)| ok > *best);
        if keep {
            by_ip.insert(key, (wallet, ok, connections));
        }
    }
    let kept: Vec<(String, i64, i64)> = by_ip.into_values().collect();
    let average = if kept.is_empty() {
        0.0
    } else {
        kept.iter().map(|(_, _, c)| *c as f64).sum::<f64>() / kept.len() as f64
    };
    let mut scores: std::collections::BTreeMap<String, f64> = Default::default();
    for (wallet, ok, connections) in kept {
        let bonus = if average > 0.0 {
            TRAFFIC_BONUS * (connections as f64 / average).min(1.0)
        } else {
            0.0
        };
        *scores.entry(wallet).or_default() += ok as f64 * (1.0 + bonus);
    }
    scores.into_iter().collect()
}

struct Share {
    wallet: String,
    score: f64,
    share_ppm: u64,
    usdc: i64,
}

/// Part de chacun (millionièmes) et montant en nano-dollars ; les arrondis restent dans la cagnotte.
fn split_pool(scores: &[(String, f64)], pool: i64) -> Vec<Share> {
    let total: f64 = scores.iter().map(|(_, s)| s).sum();
    scores
        .iter()
        .filter(|(_, s)| *s > 0.0)
        .map(|(wallet, score)| Share {
            wallet: wallet.clone(),
            score: *score,
            share_ppm: (score / total * 1e6).floor() as u64,
            usdc: (pool as f64 * score / total).floor() as i64,
        })
        .collect()
}

/// Feuille au format « StandardMerkleTree » d'OpenZeppelin :
/// keccak256(bytes.concat(keccak256(abi.encode(address, uint256)))).
fn leaf(wallet: &str, share_ppm: u64) -> [u8; 32] {
    let address: alloy::primitives::Address = wallet.parse().unwrap_or_default();
    let mut encoded = [0u8; 64];
    encoded[12..32].copy_from_slice(address.as_slice());
    encoded[56..64].copy_from_slice(&share_ppm.to_be_bytes());
    alloy::primitives::keccak256(alloy::primitives::keccak256(encoded)).0
}

/// Racine et preuve de chaque part (dans l'ordre de `shares`). Paires triées avant hachage,
/// comme `MerkleProof.verify` d'OpenZeppelin.
fn merkle(shares: &[Share]) -> ([u8; 32], Vec<Vec<[u8; 32]>>) {
    let leaves: Vec<[u8; 32]> = shares
        .iter()
        .map(|s| leaf(&s.wallet, s.share_ppm))
        .collect();
    if leaves.is_empty() {
        return ([0; 32], Vec::new());
    }
    let mut positions: Vec<usize> = (0..leaves.len()).collect();
    let mut proofs: Vec<Vec<[u8; 32]>> = vec![Vec::new(); leaves.len()];
    let mut level = leaves;
    while level.len() > 1 {
        let mut next = Vec::with_capacity(level.len().div_ceil(2));
        for pair in level.chunks(2) {
            next.push(match pair {
                [a, b] => {
                    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                    let mut buf = [0u8; 64];
                    buf[..32].copy_from_slice(lo);
                    buf[32..].copy_from_slice(hi);
                    alloy::primitives::keccak256(buf).0
                }
                [a] => *a,
                _ => unreachable!(),
            });
        }
        for (i, pos) in positions.iter_mut().enumerate() {
            let sibling = *pos ^ 1;
            if sibling < level.len() {
                proofs[i].push(level[sibling]);
            }
            *pos /= 2;
        }
        level = next;
    }
    (level[0], proofs)
}

fn counter(claim: &serde_json::Value, key: &str) -> i64 {
    claim[key].as_i64().unwrap_or(0).max(0)
}

fn record_hour(db: &Connection, node: &str, t: i64, ok: bool, connections: i64, bytes: i64) {
    let _ = db.execute(
        "INSERT INTO node_hours (node, hour, ok, total, connections, bytes)
         VALUES (?1, ?2, ?3, 1, ?4, ?5)
         ON CONFLICT(node, hour) DO UPDATE SET
             ok = ok + excluded.ok, total = total + 1,
             connections = connections + excluded.connections, bytes = bytes + excluded.bytes",
        params![node, t / 3600, i64::from(ok), connections, bytes],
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
        .map_err(|_| "unreachable (port 443 open? HTTPS certificate ready?)".to_string())?;
    if !resp.status().is_success() {
        return Err(format!("status {}", resp.status()));
    }
    let body = resp.bytes().await.map_err(|e| e.to_string())?;
    if body.len() > 4096 {
        return Err("answer too large".into());
    }
    serde_json::from_slice(&body).map_err(|_| "not JSON".to_string())
}

/// Le chemin du navigateur : WebSocket sur `/tor?relay=…` vers un relais de garde, puis un
/// ClientHello TLS. Toute réponse TLS (poignée de main ou alerte) prouve que le relais répond.
async fn probe_tunnel(host: &str, addr: SocketAddr, guard: SocketAddrV4) -> Result<(), String> {
    let key: [u8; 16] = rand_bytes();
    let resp = pinned_client(host, addr)?
        .get(format!("https://{host}/tor?relay={guard}"))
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
    .map_err(|_| "the Tor relay did not answer in time".to_string())?
    .map_err(|_| "the tunnel closed without an answer from the Tor relay".to_string())
    .and_then(|(opcode, first)| {
        // 0x16 : poignée de main TLS ; 0x15 : alerte TLS. Les deux viennent du relais Tor.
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

/// Reprend la liste des relais de garde dans la carte du réseau Tor de la passerelle.
async fn load_guards(nodes: &Nodes, tordir: &crate::tordir::TorDir) {
    let Some(compressed) = tordir.files.read().await.consensus.clone() else {
        return;
    };
    let mut text = String::new();
    if brotli::Decompressor::new(&compressed[..], 4096)
        .read_to_string(&mut text)
        .is_ok()
    {
        let guards = guards_from_consensus(&text);
        if !guards.is_empty()
            && let Ok(mut g) = nodes.guards.lock()
        {
            *g = guards;
        }
    }
}

/// Sonde tous les nœuds, sans fin.
pub async fn run(nodes: Arc<Nodes>, tordir: Arc<crate::tordir::TorDir>) {
    use futures_util::StreamExt;
    loop {
        load_guards(&nodes, &tordir).await;
        let all = nodes.all();
        futures_util::stream::iter(all)
            .for_each_concurrent(PROBE_PARALLEL, |(node, url)| {
                let nodes = nodes.clone();
                async move {
                    let (ok, counters, ip) = if url == WEBRTC {
                        // Mode WebRTC : présent s'il demande du travail à Mycel.
                        nodes
                            .broker
                            .get()
                            .and_then(|b| b.presence(&node))
                            .map(|(present, ip, counters)| (present, counters, ip))
                            .unwrap_or((false, None, None))
                    } else {
                        nodes.probe(&node, &url).await
                    };
                    nodes.record(&node, ok, counters, ip);
                }
            })
            .await;
        nodes.prune();
        nodes.close_weeks();
        tokio::time::sleep(PROBE_EVERY).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_addresses_are_checked() {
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

    #[test]
    fn guards_are_read_from_the_consensus() {
        let text = "r A x 2026-12-02 10:00:00 1.2.3.4 9001 0\ns Fast Guard Running Stable Valid\n\
                    r B y 2026-12-02 10:00:00 5.6.7.8 443 0\ns Fast Running Valid\n";
        assert_eq!(
            guards_from_consensus(text),
            vec!["1.2.3.4:9001".parse().unwrap()]
        );
    }

    #[tokio::test]
    async fn registration_needs_the_wallet_signature() {
        use alloy::signers::{SignerSync, local::PrivateKeySigner};
        let nodes = Nodes::in_memory();
        let signer = PrivateKeySigner::random();
        let wallet = format!("{:#x}", signer.address());
        let node = "A".repeat(40);
        let url = "wss://node.invalid/tor";
        let issued = now();
        let other = PrivateKeySigner::random();
        let sig = other
            .sign_message_sync(registration_message(url, &node, &wallet, issued).as_bytes())
            .unwrap();
        let req = Registration {
            url: url.into(),
            node: node.clone(),
            wallet: wallet.clone(),
            issued,
            signature: sig.to_string(),
            secret_hash: None,
        };
        assert_eq!(nodes.register(&req).await.unwrap_err().0, 403);
        // Bonne signature, mais un message trop ancien.
        let old = issued - 2 * SIGNED_FOR;
        let sig = signer
            .sign_message_sync(registration_message(url, &node, &wallet, old).as_bytes())
            .unwrap();
        let req = Registration {
            issued: old,
            signature: sig.to_string(),
            ..req
        };
        assert_eq!(nodes.register(&req).await.unwrap_err().0, 400);
        // Bonne signature, à jour : le nœud doit encore répondre (ici, nom inexistant).
        let sig = signer
            .sign_message_sync(registration_message(url, &node, &wallet, issued).as_bytes())
            .unwrap();
        let req = Registration {
            issued,
            signature: sig.to_string(),
            ..req
        };
        assert_eq!(nodes.register(&req).await.unwrap_err().0, 422);
        assert!(nodes.stats(&wallet).is_empty());
        // Adresse déjà tenue par un autre nœud en ligne : refusée avant toute sonde.
        nodes
            .db
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO nodes (node, wallet, url, registered_at, last_ok, up)
                 VALUES ('B', '0xvictim', ?1, ?2, ?2, 1)",
                params![url, now()],
            )
            .unwrap();
        assert_eq!(nodes.register(&req).await.unwrap_err().0, 409);
    }

    #[test]
    fn uptime_traffic_and_share_follow_probes() {
        let nodes = Nodes::in_memory();
        {
            let db = nodes.db.lock().unwrap();
            for (id, url) in [
                ("N1", "wss://a.example.org/tor"),
                ("N2", "wss://b.example.org/tor"),
            ] {
                db.execute(
                    "INSERT INTO nodes (node, wallet, url, registered_at) VALUES (?1, '0xabc', ?2, 0)",
                    params![id, url],
                )
                .unwrap();
            }
        }
        assert!(nodes.bridges().is_empty());
        nodes.record("N1", true, Some((10, 1000)), Some("1.1.1.1".into()));
        nodes.record("N2", true, None, Some("2.2.2.2".into()));
        assert_eq!(nodes.bridges().len(), 2);
        nodes.record("N1", false, Some((15, 1500)), None);
        // Compteurs repartis de zéro (redémarrage) : 3 nouvelles connexions.
        nodes.record("N1", true, Some((3, 300)), None);
        assert_eq!(nodes.bridges().len(), 2);
        let s = nodes.stats("0xABC");
        let n1 = s.iter().find(|n| n.node == "N1").unwrap();
        assert!(n1.online);
        assert_eq!(n1.uptime_24h, Some(2.0 / 3.0));
        assert_eq!(n1.connections_24h, 10 + 5 + 3);
        assert_eq!(n1.bytes_24h, 1000 + 500 + 300);
        assert_eq!(n1.share_7d, Some(2.0 / 3.0));
        assert_eq!(n1.host, "a.example.org");
        let summary = nodes.summary();
        assert_eq!(summary["online"], 2);
        assert_eq!(summary["operators"], 1);
    }
    #[test]
    fn weeks_start_on_monday() {
        // Lundi 30 novembre 2026, 00:00 UTC.
        let monday = 1_795_996_800;
        let w = week_of(monday);
        assert_eq!(week_start(w), monday);
        assert_eq!(week_of(monday - 1), w - 1);
        assert_eq!(week_of(monday + 7 * 86_400 - 1), w);
    }

    fn hour(db: &Connection, node: &str, h: i64, ok: i64, connections: i64) {
        db.execute(
            "INSERT INTO node_hours (node, hour, ok, total, connections, bytes) VALUES (?1, ?2, ?3, 6, ?4, 0)",
            params![node, h, ok, connections],
        )
        .unwrap();
    }

    #[test]
    fn one_share_per_ip_and_a_capped_traffic_bonus() {
        let nodes = Nodes::in_memory();
        let db = nodes.db.lock().unwrap();
        for (node, wallet, ip) in [
            ("A", "0xaaaa", "1.1.1.1"),
            // Deux nœuds derrière la même adresse : une seule part (le meilleur).
            ("B1", "0xbbbb", "2.2.2.2"),
            ("B2", "0xbbbb", "2.2.2.2"),
            ("C", "0xcccc", "3.3.3.3"),
        ] {
            db.execute(
                "INSERT INTO nodes (node, wallet, url, registered_at, ip) VALUES (?1, ?2, 'wss://x.example.org/tor', 0, ?3)",
                params![node, wallet, ip],
            )
            .unwrap();
        }
        hour(&db, "A", 10, 6, 0);
        hour(&db, "B1", 10, 6, 0);
        hour(&db, "B2", 10, 5, 0);
        // Beaucoup de trafic annoncé : bonus plafonné à +25 %.
        hour(&db, "C", 10, 6, 1_000_000);
        let scores: std::collections::HashMap<String, f64> =
            wallet_scores(&db, 0, 100, &Default::default())
                .into_iter()
                .collect();
        assert_eq!(scores["0xaaaa"], 6.0);
        assert_eq!(scores["0xbbbb"], 6.0);
        assert_eq!(scores["0xcccc"], 6.0 * 1.25);
        // Hors de la fenêtre : rien.
        assert!(wallet_scores(&db, 11, 100, &Default::default()).is_empty());
        // Le nœud de Mycel (exclu) ne compte plus ; les autres, si.
        let excluded = ["0xcccc".to_string()].into_iter().collect();
        let scores: std::collections::HashMap<String, f64> =
            wallet_scores(&db, 0, 100, &excluded).into_iter().collect();
        assert!(!scores.contains_key("0xcccc"));
        assert_eq!(scores["0xaaaa"], 6.0);
    }

    #[test]
    fn closed_weeks_split_the_pool_with_a_verifiable_merkle_root() {
        let nodes = Nodes::in_memory();
        let ledger = crate::billing::Ledger::in_memory();
        nodes.set_ledger(ledger.clone());
        let id = crate::billing::account_id("payeur");
        ledger.credit(&id, 100 * crate::billing::NANO).unwrap();
        // Une semaine close (il y a deux semaines) : 4 $ de cagnotte ce jour-là.
        let week = week_of(now()) - 2;
        let day = (week_start(week) / 86_400 + 1) as u64;
        let split = crate::billing::Split {
            revenue: 20 * crate::billing::NANO,
            chutes: 4 * crate::billing::NANO,
            mycel: 12 * crate::billing::NANO,
            miners: 4 * crate::billing::NANO,
        };
        ledger.settle(&id, 0, split, day);
        let w1 = "0x1111111111111111111111111111111111111111";
        let w2 = "0x2222222222222222222222222222222222222222";
        {
            let db = nodes.db.lock().unwrap();
            for (node, wallet, ip) in [("N1", w1, "1.1.1.1"), ("N2", w2, "2.2.2.2")] {
                db.execute(
                    "INSERT INTO nodes (node, wallet, url, registered_at, ip) VALUES (?1, ?2, 'wss://x.example.org/tor', 0, ?3)",
                    params![node, wallet, ip],
                )
                .unwrap();
            }
            let h = week_start(week) / 3600 + 30;
            hour(&db, "N1", h, 6, 0);
            hour(&db, "N2", h, 3, 0);
            hour(&db, "N2", h + 1, 3, 0);
        }
        nodes.close_weeks();
        let file = nodes.rewards_week(week).unwrap();
        assert_eq!(file["pool_usd"], 4.0);
        let shares = file["shares"].as_array().unwrap();
        assert_eq!(shares.len(), 2);
        for s in shares {
            assert_eq!(s["share_ppm"], 500_000);
            assert_eq!(s["usdc"], 2.0);
            // La preuve remonte jusqu'à la racine publiée.
            let mut h = leaf(s["wallet"].as_str().unwrap(), 500_000);
            for p in s["proof"].as_array().unwrap() {
                let p: [u8; 32] = hex::decode(&p.as_str().unwrap()[2..])
                    .unwrap()
                    .try_into()
                    .unwrap();
                let (lo, hi) = if h <= p { (h, p) } else { (p, h) };
                h = alloy::primitives::keccak256([lo, hi].concat()).0;
            }
            assert_eq!(
                format!("0x{}", hex::encode(h)),
                file["root"].as_str().unwrap()
            );
        }
        // La semaine sans personne en ligne (la suivante) reporte sa cagnotte : elle est close aussi.
        assert!(nodes.rewards_week(week + 1).is_some());
        let mine = nodes.wallet_rewards(w1);
        assert_eq!(mine["earned_usd"], 2.0);
        assert_eq!(mine["paid_usd"], 0.0);
        // Une deuxième clôture ne change rien.
        nodes.close_weeks();
        assert_eq!(
            nodes.rewards_week(week).unwrap()["shares"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
    }

    #[tokio::test]
    async fn webrtc_nodes_register_while_connected_with_their_secret() {
        use alloy::signers::{SignerSync, local::PrivateKeySigner};
        let nodes = Nodes::in_memory();
        let broker = crate::rtc::Broker::new();
        nodes.set_broker(broker.clone());
        let signer = PrivateKeySigner::random();
        let wallet = format!("{:#x}", signer.address());
        let node = "C".repeat(40);
        let secret = "s".repeat(40);
        let request = |hash: &str| {
            let issued = now();
            let sig = signer
                .sign_message_sync(registration_message(WEBRTC, &node, &wallet, issued).as_bytes())
                .unwrap();
            Registration {
                url: WEBRTC.into(),
                node: node.clone(),
                wallet: wallet.clone(),
                issued,
                signature: sig.to_string(),
                secret_hash: Some(hash.to_string()),
            }
        };
        let hash = crate::rtc::secret_hash(&secret);
        // Pas encore connecté à Mycel : refusé.
        assert_eq!(nodes.register(&request(&hash)).await.unwrap_err().0, 422);
        // Le nœud demande du travail (attente longue, laissée en cours).
        {
            let (broker, node, secret) = (broker.clone(), node.clone(), secret.clone());
            tokio::spawn(async move {
                broker
                    .poll(&node, &secret, None, Some("9.9.9.9".into()), Some((4, 400)))
                    .await
            });
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        nodes.register(&request(&hash)).await.unwrap();
        assert_eq!(nodes.secret_hash_of(&node).as_deref(), Some(hash.as_str()));
        assert_eq!(nodes.rtc_nodes(), vec![node.clone()]);
        let s = &nodes.stats(&wallet)[0];
        assert_eq!(s.host, "WebRTC");
        // Pas proposé comme pont direct.
        assert!(nodes.bridges().is_empty());
        // Un autre secret pour ce nœud : refusé.
        let other = crate::rtc::secret_hash("other-secret-other-secret-other-secret");
        assert_eq!(nodes.register(&request(&other)).await.unwrap_err().0, 409);
    }
}
