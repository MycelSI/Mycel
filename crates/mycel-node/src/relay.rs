//! Le relais : WebSocket du navigateur → ORPort d'un relais de garde Tor.
//!
//! Le navigateur choisit lui-même le relais de garde dans la carte du réseau Tor et l'indique
//! (`/tor?relay=ip:port`). Le nœud n'accepte que des relais de garde de la carte en cours : il
//! ne sert pas de proxy vers n'importe quelle adresse. Le TLS du lien Tor passe à l'intérieur,
//! de bout en bout avec le relais de garde : le nœud ne voit que des octets chiffrés.

use std::collections::HashSet;
use std::io::Read;
use std::net::SocketAddrV4;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::Router;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{RwLock, Semaphore};

use crate::config::APP;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Connexions simultanées au plus.
const MAX_CONNECTIONS: usize = 512;
const CONSENSUS_EVERY: Duration = Duration::from_secs(3600);

#[derive(Default)]
pub struct Stats {
    pub active: AtomicU64,
    pub total: AtomicU64,
    pub bytes: AtomicU64,
}

pub struct Relay {
    pub wallet: String,
    pub node: String,
    pub stats: Stats,
    guards: RwLock<HashSet<SocketAddrV4>>,
    slots: Arc<Semaphore>,
}

impl Relay {
    pub fn new(wallet: String, node: String) -> Arc<Self> {
        Arc::new(Self {
            wallet,
            node,
            stats: Stats::default(),
            guards: RwLock::new(HashSet::new()),
            slots: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
        })
    }

    pub async fn guard_count(&self) -> usize {
        self.guards.read().await.len()
    }

    pub async fn is_guard(&self, addr: &SocketAddrV4) -> bool {
        self.guards.read().await.contains(addr)
    }

    /// Une place pour une connexion de plus (mode WebRTC), ou rien si le nœud est plein.
    pub fn try_slot(&self) -> Option<tokio::sync::OwnedSemaphorePermit> {
        self.slots.clone().try_acquire_owned().ok()
    }

    pub fn router(self: &Arc<Self>) -> Router {
        Router::new()
            .route("/tor", get(tunnel))
            .route("/.well-known/mycel-node", get(well_known))
            .route("/", get(|| async { "Mycel node\n" }))
            .with_state(self.clone())
    }
}

/// Relais de garde (Guard, Running, Valid) de la carte du réseau Tor : `r` donne l'adresse,
/// la ligne `s` suivante les drapeaux.
pub fn guards_from_consensus(text: &str) -> HashSet<SocketAddrV4> {
    let mut out = HashSet::new();
    let mut current: Option<SocketAddrV4> = None;
    for line in text.lines() {
        if let Some(r) = line.strip_prefix("r ") {
            // r Pseudo Identité Date Heure IP ORPort DirPort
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
                out.insert(addr);
            }
        }
    }
    out
}

/// Garde la liste des relais de garde à jour (carte servie par Mycel, compressée en brotli).
pub async fn keep_guards(relay: Arc<Relay>) {
    let http = reqwest::Client::new();
    loop {
        let url = format!("{APP}/mycel/tor/consensus.txt.br");
        let fetched = async {
            let body = http
                .get(&url)
                .timeout(Duration::from_secs(60))
                .send()
                .await
                .ok()?
                .error_for_status()
                .ok()?
                .bytes()
                .await
                .ok()?;
            let mut text = String::new();
            brotli::Decompressor::new(&body[..], 4096)
                .read_to_string(&mut text)
                .ok()?;
            Some(guards_from_consensus(&text))
        }
        .await;
        let ok = match fetched {
            Some(g) if g.len() > 100 => {
                *relay.guards.write().await = g;
                true
            }
            _ => false,
        };
        tokio::time::sleep(if ok {
            CONSENSUS_EVERY
        } else {
            Duration::from_secs(60)
        })
        .await;
    }
}

async fn well_known(State(relay): State<Arc<Relay>>) -> Response {
    axum::Json(serde_json::json!({
        "node": relay.node,
        "wallet": relay.wallet,
        "version": VERSION,
        "active": relay.stats.active.load(Ordering::Relaxed),
        "connections": relay.stats.total.load(Ordering::Relaxed),
        "bytes": relay.stats.bytes.load(Ordering::Relaxed),
    }))
    .into_response()
}

#[derive(Deserialize)]
struct Target {
    relay: String,
}

async fn tunnel(
    State(relay): State<Arc<Relay>>,
    Query(t): Query<Target>,
    ws: WebSocketUpgrade,
) -> Response {
    let Ok(addr) = t.relay.parse::<SocketAddrV4>() else {
        return (axum::http::StatusCode::BAD_REQUEST, "relay=ip:port").into_response();
    };
    if !relay.guards.read().await.contains(&addr) {
        return (axum::http::StatusCode::FORBIDDEN, "not a Tor guard").into_response();
    }
    let Ok(permit) = relay.slots.clone().try_acquire_owned() else {
        return (axum::http::StatusCode::SERVICE_UNAVAILABLE, "busy").into_response();
    };
    ws.max_message_size(1 << 20)
        .on_upgrade(move |socket| async move {
            relay.stats.active.fetch_add(1, Ordering::Relaxed);
            relay.stats.total.fetch_add(1, Ordering::Relaxed);
            pipe(socket, addr, &relay.stats).await;
            relay.stats.active.fetch_sub(1, Ordering::Relaxed);
            drop(permit);
        })
}

/// Recopie WebSocket ↔ relais de garde jusqu'à la fermeture de l'un des deux côtés.
async fn pipe(socket: WebSocket, addr: SocketAddrV4, stats: &Stats) {
    let Ok(Ok(tcp)) = tokio::time::timeout(Duration::from_secs(10), TcpStream::connect(addr)).await
    else {
        return;
    };
    let _ = tcp.set_nodelay(true);
    let (mut tcp_read, mut tcp_write) = tcp.into_split();
    let (mut ws_tx, mut ws_rx) = socket.split();
    let up = async {
        while let Some(Ok(msg)) = ws_rx.next().await {
            match msg {
                Message::Binary(data) => {
                    stats.bytes.fetch_add(data.len() as u64, Ordering::Relaxed);
                    if tcp_write.write_all(&data).await.is_err() {
                        break;
                    }
                }
                Message::Close(_) => break,
                _ => {}
            }
        }
        let _ = tcp_write.shutdown().await;
    };
    let down = async {
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            match tcp_read.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    stats.bytes.fetch_add(n as u64, Ordering::Relaxed);
                    if ws_tx
                        .send(Message::Binary(buf[..n].to_vec().into()))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            }
        }
        let _ = ws_tx.close().await;
    };
    tokio::select! {
        _ = up => {}
        _ = down => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_running_valid_guards_are_kept() {
        let text = "\
r A AAAA 2026-12-02 10:00:00 1.2.3.4 9001 0
m x
s Fast Guard Running Stable Valid
r B BBBB 2026-12-02 10:00:00 5.6.7.8 443 0
s Fast Running Stable Valid
r C CCCC 2026-12-02 10:00:00 9.9.9.9 9001 0
s Guard Valid
";
        let g = guards_from_consensus(text);
        assert_eq!(g.len(), 1);
        assert!(g.contains(&"1.2.3.4:9001".parse().unwrap()));
    }
}
