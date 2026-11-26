//! Passerelle Mycel.
//!
//! Elle relaie vers Chutes des requêtes déjà chiffrées par le client, en ajoutant la clé API
//! Chutes, qui ne quitte jamais ce serveur. Elle ne voit que du chiffré et n'enregistre rien :
//! pas de journal par requête, pas d'adresse IP, pas de corps de requête, pas de stockage.
//!
//! Points d'entrée, qui reprennent les chemins de Chutes pour que le client reste le même :
//! - `GET  /health`                              (sans authentification)
//! - `GET  /v1/models`                           catalogue, mis en cache 60 s
//! - `GET  /e2e/instances/{chute_id}`            clés publiques + nonces, depuis un stock partagé
//! - `GET  /chutes/{chute_id}/evidence?nonce=…`  preuve d'attestation (le client la vérifie)
//! - `POST /e2e/invoke`                          blob chiffré, réponse chiffrée renvoyée en flux

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;
use tokio::sync::Mutex;

const CHUTES_API: &str = "https://api.chutes.ai";
const CHUTES_LLM: &str = "https://llm.chutes.ai";
/// Chemins d'inférence que l'on accepte de relayer.
const ALLOWED_E2E_PATHS: &[&str] = &["/v1/chat/completions", "/v1/completions"];
const MAX_BODY_BYTES: usize = 10 * 1024 * 1024;
/// Limites documentées par Chutes, par compte : on reste en dessous.
const INSTANCES_PER_MINUTE: usize = 10;
const EVIDENCE_PER_MINUTE: usize = 60;
/// Marge avant l'expiration des nonces annoncée par Chutes.
const NONCE_SAFETY_MARGIN: Duration = Duration::from_secs(10);
const MODELS_CACHE_TTL: Duration = Duration::from_secs(60);

// ---------------------------------------------------------------------------
// Configuration et état
// ---------------------------------------------------------------------------

struct Config {
    chutes_api_key: String,
    tokens: Vec<String>,
    addr: SocketAddr,
}

impl Config {
    fn from_env() -> Result<Self, String> {
        let chutes_api_key =
            std::env::var("CHUTES_API_KEY").map_err(|_| "CHUTES_API_KEY manquante".to_string())?;
        let tokens: Vec<String> = std::env::var("MYCEL_TEST_TOKENS")
            .map_err(|_| "MYCEL_TEST_TOKENS manquante".to_string())?
            .split(',')
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        if tokens.iter().any(|t| t.len() < 32) || tokens.is_empty() {
            return Err("MYCEL_TEST_TOKENS : au moins un jeton, de 32 caractères minimum".into());
        }
        let addr = std::env::var("MYCEL_GATEWAY_ADDR")
            .unwrap_or_else(|_| "0.0.0.0:8080".into())
            .parse()
            .map_err(|e| format!("MYCEL_GATEWAY_ADDR invalide : {e}"))?;
        Ok(Self {
            chutes_api_key,
            tokens,
            addr,
        })
    }
}

#[derive(Clone, Deserialize, Serialize)]
struct Instance {
    instance_id: String,
    e2e_pubkey: String,
    nonces: VecDeque<String>,
}

#[derive(Deserialize)]
struct UpstreamInstances {
    instances: Vec<Instance>,
    #[serde(default)]
    nonce_expires_in: Option<u64>,
}

/// Stock de nonces d'invocation d'un chute, partagé entre tous les clients.
struct NoncePool {
    instances: Vec<Instance>,
    expires_at: Instant,
}

impl NoncePool {
    fn usable(&self) -> bool {
        Instant::now() < self.expires_at && self.instances.iter().any(|i| !i.nonces.is_empty())
    }
}

/// Limiteur à fenêtre glissante d'une minute.
struct Window {
    limit: usize,
    hits: VecDeque<Instant>,
}

impl Window {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            hits: VecDeque::new(),
        }
    }

    /// Enregistre un appel s'il reste de la place, sinon renvoie le temps d'attente.
    fn try_hit(&mut self) -> Result<(), Duration> {
        let now = Instant::now();
        while self
            .hits
            .front()
            .is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(60))
        {
            self.hits.pop_front();
        }
        if self.hits.len() >= self.limit {
            let oldest = *self.hits.front().expect("fenêtre pleine");
            return Err(Duration::from_secs(60).saturating_sub(now.duration_since(oldest)));
        }
        self.hits.push_back(now);
        Ok(())
    }
}

struct AppState {
    cfg: Config,
    http: reqwest::Client,
    pools: Mutex<HashMap<String, NoncePool>>,
    instances_window: Mutex<Window>,
    evidence_window: Mutex<Window>,
    models_cache: Mutex<Option<(Instant, Bytes)>>,
}

type Shared = Arc<AppState>;

// ---------------------------------------------------------------------------
// Erreurs : messages courts, jamais de contenu client.
// ---------------------------------------------------------------------------

struct ApiError {
    status: StatusCode,
    message: String,
    retry_after: Option<Duration>,
}

impl ApiError {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
            retry_after: None,
        }
    }

    fn rate_limited(wait: Duration) -> Self {
        Self {
            status: StatusCode::TOO_MANY_REQUESTS,
            message: "trop de requêtes, réessaie plus tard".into(),
            retry_after: Some(wait),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut resp = (
            self.status,
            Json(serde_json::json!({"detail": self.message})),
        )
            .into_response();
        if let Some(wait) = self.retry_after {
            let secs = wait.as_secs().max(1).to_string();
            if let Ok(v) = HeaderValue::from_str(&secs) {
                resp.headers_mut().insert(header::RETRY_AFTER, v);
            }
        }
        resp
    }
}

impl From<reqwest::Error> for ApiError {
    fn from(_: reqwest::Error) -> Self {
        // Pas de détail : l'erreur pourrait contenir l'URL ou des en-têtes.
        Self::new(StatusCode::BAD_GATEWAY, "Chutes injoignable")
    }
}

// ---------------------------------------------------------------------------
// Validation des entrées
// ---------------------------------------------------------------------------

fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.char_indices().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// Identifiants et nonces opaques de Chutes : caractères sûrs, longueur bornée.
fn is_token(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn authorize(state: &AppState, headers: &HeaderMap) -> Result<(), ApiError> {
    let presented = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    let ok = state.cfg.tokens.iter().fold(false, |acc, t| {
        acc | bool::from(t.as_bytes().ct_eq(presented.as_bytes()))
    });
    if ok {
        Ok(())
    } else {
        Err(ApiError::new(StatusCode::UNAUTHORIZED, "jeton invalide"))
    }
}

/// Relaie une réponse amont telle quelle (statut + type de contenu + corps).
async fn passthrough(resp: reqwest::Response) -> Result<Response, ApiError> {
    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let content_type = resp.headers().get(header::CONTENT_TYPE).cloned();
    let body = resp.bytes().await?;
    let mut out = Response::new(Body::from(body));
    *out.status_mut() = status;
    if let Some(ct) = content_type {
        out.headers_mut().insert(header::CONTENT_TYPE, ct);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Points d'entrée
// ---------------------------------------------------------------------------

async fn health() -> &'static str {
    "ok"
}

async fn models(State(state): State<Shared>, headers: HeaderMap) -> Result<Response, ApiError> {
    authorize(&state, &headers)?;
    let mut cache = state.models_cache.lock().await;
    if let Some((at, body)) = cache.as_ref()
        && at.elapsed() < MODELS_CACHE_TTL
    {
        return Ok(([(header::CONTENT_TYPE, "application/json")], body.clone()).into_response());
    }
    let resp = state
        .http
        .get(format!("{CHUTES_LLM}/v1/models"))
        .send()
        .await?;
    if !resp.status().is_success() {
        return passthrough(resp).await;
    }
    let body = resp.bytes().await?;
    *cache = Some((Instant::now(), body.clone()));
    Ok(([(header::CONTENT_TYPE, "application/json")], body).into_response())
}

async fn e2e_instances(
    State(state): State<Shared>,
    Path(chute_id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    authorize(&state, &headers)?;
    if !is_uuid(&chute_id) {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "chute_id invalide"));
    }

    let mut pools = state.pools.lock().await;
    if !pools.get(&chute_id).is_some_and(NoncePool::usable) {
        state
            .instances_window
            .lock()
            .await
            .try_hit()
            .map_err(ApiError::rate_limited)?;
        let resp = state
            .http
            .get(format!("{CHUTES_API}/e2e/instances/{chute_id}"))
            .bearer_auth(&state.cfg.chutes_api_key)
            .send()
            .await?;
        if !resp.status().is_success() {
            return passthrough(resp).await;
        }
        let upstream: UpstreamInstances = resp
            .json()
            .await
            .map_err(|_| ApiError::new(StatusCode::BAD_GATEWAY, "réponse Chutes illisible"))?;
        let ttl = Duration::from_secs(upstream.nonce_expires_in.unwrap_or(55))
            .saturating_sub(NONCE_SAFETY_MARGIN);
        pools.insert(
            chute_id.clone(),
            NoncePool {
                instances: upstream.instances,
                expires_at: Instant::now() + ttl,
            },
        );
    }

    // Chaque client reçoit au plus un nonce par instance : un nonce n'est jamais donné deux fois.
    let pool = pools.get_mut(&chute_id).expect("stock rempli ci-dessus");
    let expires_in = pool
        .expires_at
        .saturating_duration_since(Instant::now())
        .as_secs();
    let handed: Vec<Instance> = pool
        .instances
        .iter_mut()
        .filter_map(|inst| {
            inst.nonces.pop_front().map(|n| Instance {
                instance_id: inst.instance_id.clone(),
                e2e_pubkey: inst.e2e_pubkey.clone(),
                nonces: VecDeque::from([n]),
            })
        })
        .collect();
    Ok(Json(serde_json::json!({
        "instances": handed,
        "nonce_expires_in": expires_in,
    }))
    .into_response())
}

#[derive(Deserialize)]
struct EvidenceQuery {
    nonce: String,
}

async fn evidence(
    State(state): State<Shared>,
    Path(chute_id): Path<String>,
    Query(q): Query<EvidenceQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    authorize(&state, &headers)?;
    if !is_uuid(&chute_id) {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "chute_id invalide"));
    }
    if q.nonce.len() != 64 || !q.nonce.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "nonce : 64 caractères hex",
        ));
    }
    state
        .evidence_window
        .lock()
        .await
        .try_hit()
        .map_err(ApiError::rate_limited)?;
    let resp = state
        .http
        // Le nonce est validé (64 caractères hex) : il peut aller tel quel dans l'URL.
        .get(format!(
            "{CHUTES_API}/chutes/{chute_id}/evidence?nonce={}",
            q.nonce
        ))
        .bearer_auth(&state.cfg.chutes_api_key)
        .send()
        .await?;
    passthrough(resp).await
}

fn required_header<'a>(headers: &'a HeaderMap, name: &str) -> Result<&'a str, ApiError> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| ApiError::new(StatusCode::BAD_REQUEST, format!("en-tête {name} manquant")))
}

async fn invoke(
    State(state): State<Shared>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    authorize(&state, &headers)?;
    let chute_id = required_header(&headers, "x-chute-id")?;
    let instance_id = required_header(&headers, "x-instance-id")?;
    let nonce = required_header(&headers, "x-e2e-nonce")?;
    let stream = required_header(&headers, "x-e2e-stream")?;
    let path = required_header(&headers, "x-e2e-path")?;
    if !is_uuid(chute_id)
        || !is_token(instance_id, 64)
        || !is_token(nonce, 128)
        || !matches!(stream, "true" | "false")
        || !ALLOWED_E2E_PATHS.contains(&path)
    {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "en-têtes E2EE invalides",
        ));
    }

    let resp = state
        .http
        .post(format!("{CHUTES_API}/e2e/invoke"))
        .bearer_auth(&state.cfg.chutes_api_key)
        .header("X-Chute-Id", chute_id)
        .header("X-Instance-Id", instance_id)
        .header("X-E2E-Nonce", nonce)
        .header("X-E2E-Stream", stream)
        .header("X-E2E-Path", path)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body(body)
        .send()
        .await?;

    // La réponse (chiffrée) est renvoyée en flux, sans être mise en mémoire en entier.
    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let content_type = resp.headers().get(header::CONTENT_TYPE).cloned();
    let mut out = Response::new(Body::from_stream(resp.bytes_stream()));
    *out.status_mut() = status;
    if let Some(ct) = content_type {
        out.headers_mut().insert(header::CONTENT_TYPE, ct);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Démarrage
// ---------------------------------------------------------------------------

fn app(state: Shared) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/v1/models", get(models))
        .route("/e2e/instances/{chute_id}", get(e2e_instances))
        .route("/chutes/{chute_id}/evidence", get(evidence))
        .route("/e2e/invoke", post(invoke))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .with_state(state)
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = term => {} }
}

#[tokio::main]
async fn main() {
    let cfg = match Config::from_env() {
        Ok(cfg) => cfg,
        Err(e) => {
            eprintln!("configuration : {e}");
            std::process::exit(1);
        }
    };
    let addr = cfg.addr;
    let http = reqwest::Client::builder()
        .user_agent(concat!("mycel-gateway/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(300))
        .build()
        .expect("client HTTP");
    let state = Arc::new(AppState {
        cfg,
        http,
        pools: Mutex::new(HashMap::new()),
        instances_window: Mutex::new(Window::new(INSTANCES_PER_MINUTE)),
        evidence_window: Mutex::new(Window::new(EVIDENCE_PER_MINUTE)),
        models_cache: Mutex::new(None),
    });

    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .unwrap_or_else(|e| panic!("impossible d'écouter sur {addr} : {e}"));
    // Seul message de journal : le démarrage. Aucune requête n'est journalisée.
    println!(
        "mycel-gateway {} à l'écoute sur {addr}",
        env!("CARGO_PKG_VERSION")
    );
    axum::serve(listener, app(state))
        .with_graceful_shutdown(shutdown_signal())
        .await
        .expect("serveur");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_validation() {
        assert!(is_uuid("7aa5e899-c0ba-5482-af48-d3f31d635c9f"));
        assert!(!is_uuid("7aa5e899-c0ba-5482-af48-d3f31d635c9"));
        assert!(!is_uuid("../../admin/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"));
        assert!(!is_uuid("7aa5e899xc0ba-5482-af48-d3f31d635c9f"));
    }

    #[test]
    fn token_validation_rejects_injection() {
        assert!(is_token("abc-DEF_123", 64));
        assert!(!is_token("abc\r\nX-Evil: 1", 64));
        assert!(!is_token("a/b", 64));
        assert!(!is_token("", 64));
        assert!(!is_token(&"a".repeat(65), 64));
    }

    #[test]
    fn window_limits_calls() {
        let mut w = Window::new(2);
        assert!(w.try_hit().is_ok());
        assert!(w.try_hit().is_ok());
        assert!(w.try_hit().is_err());
    }

    #[test]
    fn pool_is_unusable_when_empty_or_expired() {
        let inst = Instance {
            instance_id: "i".into(),
            e2e_pubkey: "k".into(),
            nonces: VecDeque::from(["n".to_string()]),
        };
        let fresh = NoncePool {
            instances: vec![inst.clone()],
            expires_at: Instant::now() + Duration::from_secs(30),
        };
        assert!(fresh.usable());
        let expired = NoncePool {
            instances: vec![inst],
            expires_at: Instant::now() - Duration::from_secs(1),
        };
        assert!(!expired.usable());
        let empty = NoncePool {
            instances: vec![],
            expires_at: Instant::now() + Duration::from_secs(30),
        };
        assert!(!empty.usable());
    }
}
