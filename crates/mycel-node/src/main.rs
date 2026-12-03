//! Nœud Mycel : une porte d'entrée dans le réseau Tor pour les utilisateurs de Mycel.
//!
//! Un seul programme, sans Docker ni Tor à installer :
//! - il relaie le WebSocket du navigateur vers un relais de garde Tor ([`relay`]) ;
//! - il ouvre lui-même le port 443 sur la box (UPnP) et obtient son certificat HTTPS
//!   (Let's Encrypt, nom `<ip>.sslip.io` par défaut) ;
//! - il démarre avec le système et ne s'arrête que sur `mycel-node stop` ([`service`]) ;
//! - lancé sans commande, il affiche son état ([`view`]) : fermer l'affichage n'arrête pas le nœud.

mod config;
mod net;
mod relay;
mod service;
mod view;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use clap::{Parser, Subcommand};
use futures_util::StreamExt;
use serde::Serialize;
use tokio::sync::Mutex;

use config::{Config, dir};

#[derive(Parser)]
#[command(
    name = "mycel-node",
    version,
    about = "Nœud Mycel : une porte d'entrée dans Tor pour les utilisateurs de Mycel"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Installe le nœud pour ce portefeuille, le démarre, et le lance avec le système.
    Setup {
        /// Adresse du portefeuille (0x…) liée au nœud.
        wallet: String,
        /// Votre nom de domaine (sinon <ip>.sslip.io).
        #[arg(long)]
        domain: Option<String>,
    },
    /// Affiche l'état du nœud (par défaut).
    View,
    /// Relance le nœud (et son démarrage avec le système).
    Start,
    /// Arrête le nœud et referme le port de la box. Il ne repart plus tant qu'on ne le relance pas.
    Stop,
    /// Retire le nœud de cette machine.
    Uninstall,
    /// Lien d'enregistrement (onglet Mining de l'application).
    Link,
    /// Le nœud lui-même (lancé par le système ; pas besoin de le lancer à la main).
    Run,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn main() {
    let cli = Cli::parse();
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let code = rt.block_on(async {
        match cli.cmd {
            Some(Cmd::Setup { wallet, domain }) => setup(&wallet, domain).await,
            Some(Cmd::Run) => run().await,
            Some(Cmd::View) => view::show().await,
            None => match Config::load() {
                Some(_) => view::show().await,
                // Lancé par un double-clic, sans réglages : on demande le portefeuille.
                None => ask_and_setup().await,
            },
            Some(cmd) => command(cmd),
        }
    });
    std::process::exit(code);
}

fn command(cmd: Cmd) -> i32 {
    let Some(mut cfg) = Config::load() else {
        eprintln!("Nœud pas encore installé : mycel-node setup 0xVOTRE_PORTEFEUILLE");
        return 2;
    };
    let r = match cmd {
        Cmd::Start => service::start(&mut cfg).map(|_| "Nœud relancé.".to_string()),
        Cmd::Stop => service::stop(&mut cfg).map(|_| {
            "Nœud arrêté, port de la box refermé. Il ne repartira pas tant que vous ne lancez pas « mycel-node start ».".to_string()
        }),
        Cmd::Uninstall => {
            service::uninstall(&mut cfg).map(|_| "Nœud retiré de cette machine.".to_string())
        }
        Cmd::Link => {
            let url = view::read_status().map(|s| s.url).unwrap_or_default();
            Ok(cfg.link(&url))
        }
        _ => Ok(String::new()),
    };
    match r {
        Ok(m) => {
            if !m.is_empty() {
                println!("{m}");
            }
            0
        }
        Err(e) => {
            eprintln!("Erreur : {e}");
            if cfg!(target_os = "linux") && !service::is_root() {
                eprintln!("(nœud installé avec sudo ? relancez la commande avec sudo)");
            }
            1
        }
    }
}

async fn ask_and_setup() -> i32 {
    println!("Nœud Mycel — installation");
    println!("Adresse de votre portefeuille (0x…), liée au nœud :");
    let mut line = String::new();
    if std::io::stdin().read_line(&mut line).is_err() {
        return 2;
    }
    let code = setup(line.trim(), None).await;
    if code != 0 {
        // Fenêtre ouverte par un double-clic : on laisse le temps de lire le message.
        println!("Appuyez sur Entrée pour fermer.");
        let _ = std::io::stdin().read_line(&mut String::new());
    }
    code
}

async fn setup(wallet: &str, domain: Option<String>) -> i32 {
    let wallet = match config::parse_wallet(wallet) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("Erreur : {e}");
            return 2;
        }
    };
    let previous = Config::load();
    let cfg = Config {
        wallet,
        node: previous
            .as_ref()
            .map(|c| c.node.clone())
            .unwrap_or_else(config::new_node_id),
        domain: domain.or_else(|| previous.and_then(|c| c.domain)),
        behind_proxy: None,
        enabled: true,
    };
    if let Err(e) = cfg.save() {
        eprintln!("Erreur : réglages ({}) : {e}", dir().display());
        return 1;
    }
    let _ = std::fs::remove_file(dir().join("stop"));
    println!("Installation du service (démarrage avec le système)…");
    if let Err(e) = service::install() {
        eprintln!("Erreur : {e}");
        return 1;
    }
    println!("Nœud démarré. Affichage de son état (Ctrl+C ferme l'affichage, le nœud continue).");
    tokio::time::sleep(Duration::from_secs(2)).await;
    view::show().await
}

/// État écrit par le nœud pour l'affichage.
#[derive(Clone, Default, Serialize, serde::Deserialize)]
pub struct Status {
    pub state: String,
    pub wallet: String,
    pub node: String,
    pub url: String,
    pub public_ip: Option<String>,
    pub port: String,
    pub port_ok: bool,
    pub cert: String,
    pub cgnat: bool,
    pub guards: usize,
    pub active: u64,
    pub total: u64,
    pub bytes: u64,
    pub started_at: u64,
    pub updated_at: u64,
    pub version: String,
}

fn write_status(s: &Status) {
    let tmp = dir().join("status.json.tmp");
    if std::fs::write(&tmp, serde_json::to_vec_pretty(s).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(&tmp, dir().join("status.json"));
    }
}

async fn fail(status: &Mutex<Status>, message: String) -> i32 {
    let mut s = status.lock().await;
    s.state = format!("error: {message}");
    write_status(&s);
    // Le gestionnaire du système relance le nœud après une erreur.
    1
}

/// Le nœud lui-même.
async fn run() -> i32 {
    let Some(cfg) = Config::load() else {
        eprintln!("pas de réglages : mycel-node setup 0xVOTRE_PORTEFEUILLE");
        return 2;
    };
    if !cfg.enabled {
        // Arrêté par l'opérateur : on ne repart pas.
        return 0;
    }
    let _ = std::fs::create_dir_all(dir());
    let _ = std::fs::remove_file(dir().join("stop"));
    let relay = relay::Relay::new(cfg.wallet.clone(), cfg.node.clone());
    tokio::spawn(relay::keep_guards(relay.clone()));

    let status = Arc::new(Mutex::new(Status {
        state: "starting".into(),
        wallet: cfg.wallet.clone(),
        node: cfg.node.clone(),
        started_at: now(),
        version: relay::VERSION.into(),
        cert: "—".into(),
        ..Default::default()
    }));
    // État écrit toutes les 2 s ; la demande d'arrêt est regardée au même rythme.
    let stop = Arc::new(tokio::sync::Notify::new());
    {
        let (status, relay, stop) = (status.clone(), relay.clone(), stop.clone());
        tokio::spawn(async move {
            loop {
                {
                    let mut s = status.lock().await;
                    s.active = relay.stats.active.load(Ordering::Relaxed);
                    s.total = relay.stats.total.load(Ordering::Relaxed);
                    s.bytes = relay.stats.bytes.load(Ordering::Relaxed);
                    s.guards = relay.guard_count().await;
                    s.updated_at = now();
                    write_status(&s);
                }
                if dir().join("stop").exists() {
                    stop.notify_one();
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        });
    }
    {
        let stop = stop.clone();
        tokio::spawn(async move {
            shutdown_signal().await;
            stop.notify_one();
        });
    }

    let handle = axum_server::Handle::new();
    let app = relay.router();

    // Derrière le proxy HTTPS du serveur Mycel : en clair, ni box ni certificat.
    if let Some(proxy) = &cfg.behind_proxy {
        {
            let mut s = status.lock().await;
            s.url = proxy.public_url.clone();
            s.port = format!("derrière le proxy HTTPS ({})", proxy.listen);
            s.port_ok = true;
            s.cert = "géré par le proxy".into();
            s.state = "running".into();
        }
        let addr: std::net::SocketAddr = match proxy.listen.parse() {
            Ok(a) => a,
            Err(e) => return fail(&status, format!("MYCEL_NODE_LISTEN : {e}")).await,
        };
        let h = handle.clone();
        tokio::spawn(async move {
            stop.notified().await;
            h.graceful_shutdown(Some(Duration::from_secs(5)));
        });
        let _ = axum_server::bind(addr)
            .handle(handle)
            .serve(app.into_make_service())
            .await;
        return 0;
    }

    // IP publique et nom de domaine.
    let ip = net::public_ip().await;
    let domain = match (&cfg.domain, ip) {
        (Some(d), _) => d.clone(),
        (None, Some(ip)) => net::sslip(ip),
        (None, None) => {
            return fail(
                &status,
                "adresse IP publique introuvable (pas d'Internet ?)".into(),
            )
            .await;
        }
    };
    let url = format!("wss://{domain}/tor");

    // Port local : 443 si possible, sinon 8443 (la box renvoie son 443 vers lui).
    let listener = match std::net::TcpListener::bind("0.0.0.0:443")
        .or_else(|_| std::net::TcpListener::bind("0.0.0.0:8443"))
    {
        Ok(l) => l,
        Err(e) => return fail(&status, format!("ports 443 et 8443 occupés ({e})")).await,
    };
    let _ = listener.set_nonblocking(true);
    let local_port = listener.local_addr().map(|a| a.port()).unwrap_or(443);

    // Box : ouverture automatique du port 443.
    let map = match net::open_port(443, local_port).await {
        Ok(m) => {
            let shared = m.external_ip.is_some_and(net::is_shared);
            let mut s = status.lock().await;
            s.port = if shared {
                "votre box n'a pas d'adresse publique à elle (IP partagée par l'opérateur, CGNAT) : le nœud ne peut pas être joint depuis Internet".into()
            } else {
                m.describe()
            };
            s.port_ok = !shared;
            s.cgnat = shared;
            Some(Arc::new(m))
        }
        Err(e) => {
            let mut s = status.lock().await;
            s.port = if local_port == 443 {
                format!("{e} — derrière une box, ouvrez son port 443 vers cette machine")
            } else {
                format!(
                    "{e} — ouvrez le port 443 de la box vers le port {local_port} de cette machine"
                )
            };
            // Serveur avec une IP publique : le port 443 local suffit peut-être.
            s.port_ok = local_port == 443;
            None
        }
    };
    {
        let mut s = status.lock().await;
        s.url = url.clone();
        s.public_ip = ip.map(|i| i.to_string());
        s.cert = "en cours (Let's Encrypt)".into();
        s.state = "running".into();
        write_status(&s);
    }
    if let Some(m) = map.clone() {
        let status = status.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(net::RENEW_EVERY).await;
                if let Err(e) = m.renew().await {
                    status.lock().await.port = e;
                }
            }
        });
    }

    // Certificat HTTPS (défi TLS-ALPN sur le port 443), gardé dans certs/.
    let mut acme = rustls_acme::AcmeConfig::new([domain.clone()])
        .cache(rustls_acme::caches::DirCache::new(dir().join("certs")))
        .directory_lets_encrypt(true)
        .state();
    let acceptor = acme.axum_acceptor(acme.default_rustls_config());
    {
        let status = status.clone();
        tokio::spawn(async move {
            while let Some(event) = acme.next().await {
                status.lock().await.cert = match event {
                    Ok(_) => "prêt".into(),
                    Err(e) => format!("échec ({e}) — le port 443 est-il joignable ?"),
                };
            }
        });
    }

    {
        let (h, map, status) = (handle.clone(), map.clone(), status.clone());
        tokio::spawn(async move {
            stop.notified().await;
            if let Some(m) = map {
                m.close().await;
            }
            {
                let mut s = status.lock().await;
                s.state = "stopped".into();
                s.port = "refermé".into();
                write_status(&s);
            }
            let _ = std::fs::remove_file(dir().join("stop"));
            h.graceful_shutdown(Some(Duration::from_secs(5)));
        });
    }
    let server = match axum_server::from_tcp(listener) {
        Ok(s) => s,
        Err(e) => return fail(&status, format!("écoute : {e}")).await,
    };
    let _ = server
        .acceptor(acceptor)
        .handle(handle)
        .serve(app.into_make_service())
        .await;
    0
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = term.recv() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
