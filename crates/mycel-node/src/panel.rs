//! Panneau de contrôle du nœud, dans le navigateur de l'opérateur (double-clic sur le programme).
//!
//! Un petit serveur local, le temps que la page est ouverte :
//! - n'écoute que sur 127.0.0.1, sur un port libre tiré par le système ;
//! - une clé aléatoire par ouverture, passée dans l'adresse (`#clé`, jamais envoyée au réseau)
//!   et exigée sur chaque appel (en-tête `X-Mycel-Key`) : un autre site ouvert dans le
//!   navigateur ne peut pas piloter le nœud (l'en-tête force une vérification CORS qu'il ne
//!   passe pas) ;
//! - l'en-tête `Host` doit être 127.0.0.1:<port> (contre le « DNS rebinding ») ;
//! - s'arrête tout seul quand la page n'envoie plus de signe de vie.
//!
//! Il pilote le nœud comme la ligne de commande (fichiers d'état, service du système), et
//! transmet l'enregistrement signé à Mycel (la page ne peut pas appeler l'API directement).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use serde::Deserialize;

use crate::config::{APP, Config};

const PAGE: &str = include_str!("../assets/panel.html");
const LOGO: &[u8] = include_bytes!("../assets/logo.png");
/// Sans signe de vie de la page pendant ce temps, le panneau s'arrête (le nœud, lui, continue).
const IDLE: Duration = Duration::from_secs(120);

struct Panel {
    key: String,
    host: String,
    last_ping: Mutex<Instant>,
    /// Ce que Mycel voit du nœud (gardé 30 s).
    seen: Mutex<Option<(Instant, serde_json::Value)>>,
}

type Shared = Arc<Panel>;

fn error(status: StatusCode, message: impl Into<String>) -> Response {
    (
        status,
        axum::Json(serde_json::json!({ "error": message.into() })),
    )
        .into_response()
}

// L'erreur est la réponse HTTP à renvoyer telle quelle : sa taille ne compte pas ici.
#[allow(clippy::result_large_err)]
fn guard(p: &Panel, headers: &HeaderMap, needs_key: bool) -> Result<(), Response> {
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    if host != p.host {
        return Err(error(StatusCode::FORBIDDEN, "wrong host"));
    }
    if needs_key {
        let key = headers
            .get("x-mycel-key")
            .and_then(|h| h.to_str().ok())
            .unwrap_or("");
        if key.len() != p.key.len() || key != p.key {
            return Err(error(StatusCode::FORBIDDEN, "wrong key"));
        }
    }
    *p.last_ping.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
    Ok(())
}

pub async fn serve() -> i32 {
    let mut raw = [0u8; 24];
    let _ = getrandom::fill(&mut raw);
    let key: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let listener = match tokio::net::TcpListener::bind("127.0.0.1:0").await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("panneau : {e}");
            return 1;
        }
    };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
    let panel = Arc::new(Panel {
        key: key.clone(),
        host: format!("127.0.0.1:{port}"),
        last_ping: Mutex::new(Instant::now() + Duration::from_secs(60)),
        seen: Mutex::new(None),
    });
    let app = Router::new()
        .route("/", get(page))
        .route("/logo.png", get(logo))
        .route("/api/state", get(state))
        .route("/api/ping", post(ping))
        .route("/api/setup", post(setup))
        .route("/api/start", post(start))
        .route("/api/stop", post(stop))
        .route("/api/autostart", post(autostart))
        .route("/api/uninstall", post(uninstall))
        .route("/api/register", post(register))
        .with_state(panel.clone());
    let url = format!("http://127.0.0.1:{port}/#{key}");
    // MYCEL_NODE_NO_BROWSER : essais automatiques (la page est ouverte par le test).
    if std::env::var_os("MYCEL_NODE_NO_BROWSER").is_none() {
        crate::service::open_browser(&url);
    }
    println!("Panneau du nœud Mycel : {url}");
    let idle = {
        let panel = panel.clone();
        async move {
            loop {
                tokio::time::sleep(Duration::from_secs(10)).await;
                let last = *panel.last_ping.lock().unwrap_or_else(|e| e.into_inner());
                if Instant::now().saturating_duration_since(last) > IDLE {
                    break;
                }
            }
        }
    };
    let _ = axum::serve(listener, app)
        .with_graceful_shutdown(idle)
        .await;
    0
}

async fn page(State(p): State<Shared>, headers: HeaderMap) -> Response {
    if let Err(r) = guard(&p, &headers, false) {
        return r;
    }
    (
        [
            (header::CACHE_CONTROL, "no-store"),
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src 'self'; connect-src 'self'; frame-ancestors 'none'",
            ),
        ],
        Html(PAGE),
    )
        .into_response()
}

async fn logo(State(p): State<Shared>, headers: HeaderMap) -> Response {
    if let Err(r) = guard(&p, &headers, false) {
        return r;
    }
    ([(header::CONTENT_TYPE, "image/png")], LOGO).into_response()
}

async fn ping(State(p): State<Shared>, headers: HeaderMap) -> Response {
    match guard(&p, &headers, true) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(r) => r,
    }
}

/// Ce que Mycel voit de ce portefeuille (nœuds, récompenses), gardé 30 s.
async fn seen_by_mycel(p: &Panel, wallet: &str) -> Option<serde_json::Value> {
    if let Some((at, v)) = p.seen.lock().ok()?.as_ref()
        && at.elapsed() < Duration::from_secs(30)
    {
        return Some(v.clone());
    }
    let v: serde_json::Value = reqwest::Client::new()
        .get(format!(
            "{}/mycel/nodes/stats?wallet={wallet}",
            crate::config::api()
        ))
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json()
        .await
        .ok()?;
    if let Ok(mut s) = p.seen.lock() {
        *s = Some((Instant::now(), v.clone()));
    }
    Some(v)
}

async fn state(State(p): State<Shared>, headers: HeaderMap) -> Response {
    if let Err(r) = guard(&p, &headers, true) {
        return r;
    }
    let Some(cfg) = Config::load() else {
        return axum::Json(serde_json::json!({ "installed": false, "app": APP })).into_response();
    };
    let status = crate::view::read_status();
    let now = crate::now();
    let running = status.as_ref().is_some_and(|s| {
        now.saturating_sub(s.updated_at) < 10 && (s.state == "running" || s.state == "starting")
    });
    let url = status.as_ref().map(|s| s.url.clone()).unwrap_or_default();
    let register_url = register_url(status.as_ref());
    let seen = seen_by_mycel(&p, &cfg.wallet).await;
    let mine = seen.as_ref().and_then(|v| {
        v["nodes"]
            .as_array()?
            .iter()
            .find(|n| n["node"].as_str() == Some(cfg.node.as_str()))
            .cloned()
    });
    axum::Json(serde_json::json!({
        "installed": true,
        "app": APP,
        "wallet": cfg.wallet,
        "node": cfg.node,
        "enabled": cfg.enabled,
        "autostart": cfg.autostart,
        "running": running,
        "status": status,
        "url": url,
        "register_url": register_url,
        "mining": format!("{APP}/mining"),
        "reached_mycel": seen.is_some(),
        "registered": mine.is_some(),
        "seen": mine,
        "rewards": seen.as_ref().map(|v| v["rewards"].clone()),
    }))
    .into_response()
}

/// Les commandes du service (programmes du système) tournent hors du moteur asynchrone.
async fn blocking(f: impl FnOnce() -> Result<(), String> + Send + 'static) -> Response {
    match tokio::task::spawn_blocking(f).await {
        Ok(Ok(())) => axum::Json(serde_json::json!({ "ok": true })).into_response(),
        Ok(Err(e)) => error(StatusCode::INTERNAL_SERVER_ERROR, e),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

#[derive(Deserialize)]
struct SetupBody {
    wallet: String,
    #[serde(default)]
    domain: Option<String>,
    #[serde(default = "yes")]
    autostart: bool,
}

fn yes() -> bool {
    true
}

async fn setup(
    State(p): State<Shared>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<SetupBody>,
) -> Response {
    if let Err(r) = guard(&p, &headers, true) {
        return r;
    }
    let domain = body.domain.filter(|d| !d.trim().is_empty());
    blocking(move || {
        crate::install_for(&body.wallet, domain)?;
        let mut cfg = Config::load().ok_or("réglages introuvables")?;
        if cfg.autostart != body.autostart {
            crate::service::autostart(&mut cfg, body.autostart)?;
        }
        Ok(())
    })
    .await
}

async fn start(State(p): State<Shared>, headers: HeaderMap) -> Response {
    if let Err(r) = guard(&p, &headers, true) {
        return r;
    }
    blocking(|| {
        let mut cfg = Config::load().ok_or("nœud pas encore installé")?;
        crate::service::start(&mut cfg)
    })
    .await
}

async fn stop(State(p): State<Shared>, headers: HeaderMap) -> Response {
    if let Err(r) = guard(&p, &headers, true) {
        return r;
    }
    blocking(|| {
        let mut cfg = Config::load().ok_or("nœud pas encore installé")?;
        crate::service::stop(&mut cfg)
    })
    .await
}

#[derive(Deserialize)]
struct AutostartBody {
    on: bool,
}

async fn autostart(
    State(p): State<Shared>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<AutostartBody>,
) -> Response {
    if let Err(r) = guard(&p, &headers, true) {
        return r;
    }
    blocking(move || {
        let mut cfg = Config::load().ok_or("nœud pas encore installé")?;
        crate::service::autostart(&mut cfg, body.on)
    })
    .await
}

async fn uninstall(State(p): State<Shared>, headers: HeaderMap) -> Response {
    if let Err(r) = guard(&p, &headers, true) {
        return r;
    }
    blocking(|| {
        let mut cfg = Config::load().ok_or("nœud pas encore installé")?;
        crate::service::uninstall(&mut cfg)
    })
    .await
}

/// Adresse à enregistrer : la directe si le nœud est joignable (port ouvert, certificat prêt),
/// sinon le mode WebRTC s'il est connecté à Mycel, sinon rien (pas encore enregistrable).
fn register_url(status: Option<&crate::Status>) -> Option<String> {
    let s = status?;
    let direct = s.port_ok && (s.cert_code == "ready" || s.cert_code == "proxy");
    if direct && !s.url.is_empty() {
        Some(s.url.clone())
    } else if s.rtc_code == "connected" {
        Some("webrtc".into())
    } else {
        None
    }
}

#[derive(Deserialize)]
struct RegisterBody {
    issued: i64,
    signature: String,
    /// L'adresse signée dans la page (directe ou « webrtc ») : elle doit être l'une de celles
    /// que le nœud peut annoncer maintenant.
    url: String,
}

/// Transmet l'enregistrement signé dans la page à Mycel (adresse, nœud et portefeuille
/// viennent des réglages : la page ne peut signer que ce message-là).
async fn register(
    State(p): State<Shared>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<RegisterBody>,
) -> Response {
    if let Err(r) = guard(&p, &headers, true) {
        return r;
    }
    let Some(cfg) = Config::load() else {
        return error(StatusCode::BAD_REQUEST, "nœud pas encore installé");
    };
    let Some(allowed) = register_url(crate::view::read_status().as_ref()) else {
        return error(
            StatusCode::BAD_REQUEST,
            "the node cannot be registered yet: start it and wait a minute",
        );
    };
    if body.url != allowed {
        return error(
            StatusCode::CONFLICT,
            "the node's address changed meanwhile: sign again",
        );
    }
    let url = allowed;
    let resp = reqwest::Client::new()
        .post(format!("{}/mycel/nodes/register", crate::config::api()))
        .timeout(Duration::from_secs(60))
        .json(&serde_json::json!({
            "url": url,
            "node": cfg.node,
            "wallet": cfg.wallet,
            "issued": body.issued,
            "signature": body.signature,
            "secret_hash": crate::config::secret_hash(&cfg.secret),
        }))
        .send()
        .await;
    if let Ok(mut s) = p.seen.lock() {
        *s = None;
    }
    match resp {
        Ok(r) if r.status().is_success() => {
            axum::Json(serde_json::json!({ "ok": true })).into_response()
        }
        Ok(r) => {
            let status = r.status();
            let v: serde_json::Value = r.json().await.unwrap_or_default();
            let message = v["detail"]
                .as_str()
                .or(v["error"]["message"].as_str())
                .or(v["error"].as_str())
                .unwrap_or("Mycel refused the registration")
                .to_string();
            error(
                StatusCode::from_u16(status.as_u16()).unwrap_or(StatusCode::BAD_GATEWAY),
                message,
            )
        }
        Err(_) => error(StatusCode::BAD_GATEWAY, "Mycel could not be reached"),
    }
}
