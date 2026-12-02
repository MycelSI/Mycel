//! Nœud Mycel : un pont Tor (bridge) que le navigateur peut joindre.
//!
//! Le navigateur ne sait ouvrir ni TCP ni WebTunnel : il ouvre un WebSocket vers ce nœud, qui
//! recopie les messages binaires vers l'ORPort du pont Tor local, octet pour octet. Le TLS du
//! lien Tor passe à l'intérieur, de bout en bout entre le navigateur et le pont : le nœud voit
//! l'adresse IP de l'utilisateur (comme tout premier relais Tor), jamais le contenu.
//!
//! Le nœud sert aussi `/.well-known/mycel-node` (portefeuille et empreinte du pont) : Mycel le
//! lit pour vérifier que l'adresse enregistrée est bien tenue par ce portefeuille.
//!
//! Commandes : `serve` (dans le conteneur), `status` et `link` (pour l'opérateur).

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use clap::{Parser, Subcommand};
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Semaphore;

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Connexions simultanées au plus (chaque utilisateur en ouvre une).
const MAX_CONNECTIONS: usize = 512;
const SITE: &str = "https://mycels.xyz";
const API: &str = "https://api.mycels.xyz";

#[derive(Parser)]
#[command(
    name = "mycel-node",
    version,
    about = "Nœud Mycel : pont Tor pour les utilisateurs de Mycel"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Relais WebSocket → pont Tor (lancé par le conteneur).
    Serve,
    /// État du nœud : pont prêt, enregistrement, disponibilité vue par Mycel.
    Status,
    /// Lien d'enregistrement à ouvrir dans le navigateur (signature du portefeuille).
    Link,
}

/// Réglages, lus dans l'environnement (fichier `.env` du dossier du nœud).
struct Config {
    wallet: String,
    domain: String,
    listen: SocketAddr,
    orport: String,
    fingerprint_file: PathBuf,
}

impl Config {
    fn from_env() -> Result<Self, String> {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        let wallet = var("MYCEL_NODE_WALLET").ok_or("MYCEL_NODE_WALLET manquant")?;
        let wallet = wallet.trim().to_lowercase();
        if wallet.len() != 42
            || !wallet.starts_with("0x")
            || !wallet[2..].bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("MYCEL_NODE_WALLET : adresse 0x… de 40 caractères hexadécimaux".into());
        }
        Ok(Self {
            wallet,
            domain: var("MYCEL_NODE_DOMAIN").ok_or("MYCEL_NODE_DOMAIN manquant")?,
            listen: var("MYCEL_NODE_LISTEN")
                .unwrap_or_else(|| "0.0.0.0:8090".into())
                .parse()
                .map_err(|e| format!("MYCEL_NODE_LISTEN : {e}"))?,
            orport: var("MYCEL_NODE_ORPORT").unwrap_or_else(|| "tor:9001".into()),
            fingerprint_file: var("MYCEL_NODE_FINGERPRINT_FILE")
                .unwrap_or_else(|| "/run/mycel/fingerprint".into())
                .into(),
        })
    }

    fn bridge_url(&self) -> String {
        format!("wss://{}/tor", self.domain)
    }

    /// Empreinte du pont, écrite par Tor au premier démarrage (« pseudo EMPREINTE »).
    fn fingerprint(&self) -> Option<String> {
        let text = std::fs::read_to_string(&self.fingerprint_file).ok()?;
        let fp = text.split_whitespace().nth(1)?.to_uppercase();
        (fp.len() == 40 && fp.bytes().all(|b| b.is_ascii_hexdigit())).then_some(fp)
    }

    fn link(&self, fp: &str) -> String {
        format!(
            "{SITE}/nodes?bridge={}&fingerprint={fp}&wallet={}",
            self.bridge_url(),
            self.wallet
        )
    }
}

struct Relay {
    cfg: Config,
    slots: Arc<Semaphore>,
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let cfg = match Config::from_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("configuration : {e}");
            std::process::exit(2);
        }
    };
    match cli.cmd {
        Cmd::Serve => serve(cfg).await,
        Cmd::Status => status(&cfg).await,
        Cmd::Link => match cfg.fingerprint() {
            Some(fp) => println!("{}", cfg.link(&fp)),
            None => {
                eprintln!("Le pont Tor n'a pas encore d'empreinte : réessayer dans une minute.");
                std::process::exit(1);
            }
        },
    }
}

async fn serve(cfg: Config) {
    let listen = cfg.listen;
    let relay = Arc::new(Relay {
        cfg,
        slots: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
    });
    let app = Router::new()
        .route("/tor", get(tunnel))
        .route("/.well-known/mycel-node", get(well_known))
        .route("/", get(|| async { "Mycel node\n" }))
        .with_state(relay);
    let listener = match tokio::net::TcpListener::bind(listen).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("écoute sur {listen} : {e}");
            std::process::exit(1);
        }
    };
    eprintln!("mycel-node {VERSION} : relais sur {listen}");
    let shutdown = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    if let Err(e) = axum::serve(listener, app)
        .with_graceful_shutdown(shutdown)
        .await
    {
        eprintln!("serveur : {e}");
    }
}

async fn well_known(State(relay): State<Arc<Relay>>) -> Response {
    axum::Json(serde_json::json!({
        "wallet": relay.cfg.wallet,
        "bridge": relay.cfg.bridge_url(),
        "fingerprint": relay.cfg.fingerprint(),
        "version": VERSION,
    }))
    .into_response()
}

async fn tunnel(State(relay): State<Arc<Relay>>, ws: WebSocketUpgrade) -> Response {
    let Ok(permit) = relay.slots.clone().try_acquire_owned() else {
        return (axum::http::StatusCode::SERVICE_UNAVAILABLE, "busy").into_response();
    };
    ws.max_message_size(1 << 20)
        .on_upgrade(move |socket| async move {
            pipe(socket, &relay.cfg.orport).await;
            drop(permit);
        })
}

/// Recopie WebSocket ↔ ORPort jusqu'à la fermeture de l'un des deux côtés.
async fn pipe(socket: WebSocket, orport: &str) {
    let Ok(Ok(tcp)) =
        tokio::time::timeout(Duration::from_secs(10), TcpStream::connect(orport)).await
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
    // Le premier côté qui se ferme termine tout.
    tokio::select! {
        _ = up => {}
        _ = down => {}
    }
}

async fn status(cfg: &Config) {
    println!("Nœud Mycel {VERSION}");
    println!("  portefeuille : {}", cfg.wallet);
    println!("  adresse      : {}", cfg.bridge_url());
    let Some(fp) = cfg.fingerprint() else {
        println!("  pont Tor     : pas encore prêt (empreinte absente), réessayer dans une minute");
        return;
    };
    println!("  pont Tor     : {fp}");
    let http = reqwest::Client::new();
    // Joignable depuis Internet ? (le même chemin que celui de Mycel)
    let public = format!("https://{}/.well-known/mycel-node", cfg.domain);
    match http
        .get(&public)
        .timeout(Duration::from_secs(10))
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => println!("  HTTPS public : ok"),
        Ok(r) => println!(
            "  HTTPS public : réponse {} (ports 80 et 443 ouverts ?)",
            r.status()
        ),
        Err(e) => println!("  HTTPS public : injoignable ({e}) — ports 80 et 443 ouverts ?"),
    }
    let url = format!("{API}/mycel/nodes/stats?wallet={}", cfg.wallet);
    let seen: Option<serde_json::Value> =
        match http.get(&url).timeout(Duration::from_secs(10)).send().await {
            Ok(r) if r.status().is_success() => r.json().await.ok(),
            _ => None,
        };
    let mine = seen.as_ref().and_then(|v| {
        v["nodes"]
            .as_array()?
            .iter()
            .find(|n| n["fingerprint"].as_str() == Some(fp.as_str()))
            .cloned()
    });
    match mine {
        Some(n) => {
            println!(
                "  chez Mycel   : {} · disponibilité 24 h {} · 7 j {}",
                if n["online"].as_bool() == Some(true) {
                    "en ligne"
                } else {
                    "hors ligne"
                },
                percent(&n["uptime_24h"]),
                percent(&n["uptime_7d"]),
            );
            println!("  suivi        : {SITE}/nodes?wallet={}", cfg.wallet);
        }
        None => {
            println!(
                "  chez Mycel   : pas encore enregistré. Ouvrir ce lien et signer avec le portefeuille :"
            );
            println!("  {}", cfg.link(&fp));
        }
    }
}

fn percent(v: &serde_json::Value) -> String {
    v.as_f64()
        .map(|x| format!("{:.0} %", x * 100.0))
        .unwrap_or_else(|| "—".into())
}
