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
//! - `GET  /mycel/attestation/{chute_id}`        preuve partagée, avec nonce tiré d'un tour drand
//! - `POST /e2e/invoke`                          blob chiffré, réponse chiffrée renvoyée en flux
//!   (streaming obligatoire : les morceaux chiffrés y sont comptés pour estimer l'usage)
//! - `GET  /mycel/usage`                         solde et totaux d'usage du compte présenté
//! - `GET  /mycel/admin/reconciliation`          rapprochement avec Chutes (MYCEL_ADMIN_TOKEN)
//! - `POST /mycel/admin/credit`                  crédite un compte (MYCEL_ADMIN_TOKEN)
//! - `GET  /mycel/admin/epochs`                  cumuls par jour : chiffre, Chutes, Mycel, mineurs
//! - `GET  /mycel/deposit/info`                  moyens de paiement acceptés et limites (public)
//! - `POST /mycel/nras/gpu`                     relais vers NVIDIA NRAS (preuve GPU), sans l'IP du client
//! - `POST /mycel/free`                         essai gratuit : quelques réponses toutes les 48 h
//! - `GET|POST /mycel/keys`, `POST /mycel/keys/revoke`  clés d'API du compte (même solde)
//! - `POST /mycel/account/delete`               supprime le compte et ses clés
//! - `GET  /mycel/models`                       modèles en enclave et prix Mycel (public)
//! - `GET  /mycel/credits/keys`                  clés des crédits anonymes et leur empreinte (public)
//! - `POST /mycel/credits/issue`                 retire du solde en jetons signés à l'aveugle
//! - `POST /mycel/credits/redeem`                dépose des jetons sur un compte (créé au besoin)
//! - `POST /mycel/deposit/quote`                 devis : montant à envoyer à une adresse unique
//! - `GET  /mycel/deposit/quote/{id}`            état d'un dépôt par adresse unique
//! - `GET  /mycel/admin/treasury`                trésorerie : historique, part Chutes due (admin)
//! - `POST /mycel/admin/treasury/convert`        convertit tout de suite en TAO (admin, `{"usd": 11}`)
//! - `POST /mycel/admin/treasury/sweep`          balaie les dépôts expirés sans attendre 24 h (admin)
//!
//! Chaque requête est débitée du compte présenté (voir [`billing`]). Sans solde, rien n'est
//! envoyé ; si le solde s'épuise pendant la réponse, le flux est coupé. À la fin de chaque
//! réponse, la passerelle ajoute en clair le solde restant (`mycel_balance`), avec un drapeau
//! `low` sous le seuil : c'est l'alerte de solde bas, et le signal de la recharge automatique.

mod billing;
mod credits;
mod executor;
mod invoices;
mod nodes;
mod reconcile;
mod rtc;
mod swaps;
mod tordir;
mod usage;

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::sync::Mutex;

use crate::billing::{AccountId, HoldError, Ledger, Prices};

const CHUTES_API: &str = "https://api.chutes.ai";
const CHUTES_LLM: &str = "https://llm.chutes.ai";
/// Chemins d'inférence que l'on accepte de relayer.
const ALLOWED_E2E_PATHS: &[&str] = &["/v1/chat/completions", "/v1/completions"];
const MAX_BODY_BYTES: usize = 10 * 1024 * 1024;
/// Événement en clair envoyé quand le solde ne couvre plus la réponse.
const BALANCE_EXHAUSTED_EVENT: &str = "\n\ndata: {\"mycel_error\": \"solde épuisé\"}\n\n";
/// Rafraîchissement des prix depuis le catalogue public de Chutes.
const PRICES_REFRESH: Duration = Duration::from_secs(5 * 60);
/// Limites documentées par Chutes, par compte : on reste en dessous.
const INSTANCES_PER_MINUTE: usize = 10;
/// Enregistrements de nœuds (chacun lance des sondes sortantes) : par minute, pour tous.
const NODE_REGISTRATIONS_PER_MINUTE: usize = 10;
/// Offres WebRTC des navigateurs vers les nœuds : par minute, pour tous.
const RTC_OFFERS_PER_MINUTE: usize = 600;
const EVIDENCE_PER_MINUTE: usize = 60;
/// Limites par jeton d'accès, pour qu'un utilisateur ne puisse pas bloquer les autres.
/// Un message coûte environ 4 requêtes (modèles, instances, preuve, envoi).
/// Appels par minute, tous comptes pas encore créés confondus (dépôts et jetons de nouveaux
/// utilisateurs).
/// Délai avant de retenter Chutes après un échec du catalogue.
const CATALOG_RETRY: Duration = Duration::from_secs(30);
const NEWCOMER_REQUESTS_PER_MINUTE: usize = 300;
const PER_TOKEN_REQUESTS_PER_MINUTE: usize = 120;
/// Chaque appel prend un nonce par instance dans le stock partagé.
const PER_TOKEN_INSTANCES_PER_MINUTE: usize = 20;
const PER_TOKEN_CONCURRENT_STREAMS: usize = 4;
/// Marge avant l'expiration des nonces annoncée par Chutes.
const NONCE_SAFETY_MARGIN: Duration = Duration::from_secs(10);
/// Durée de vie minimale d'un nonce distribué : le temps de vérifier l'attestation et d'envoyer.
/// Le client vérifie maintenant en parallèle et garde ses vérifications : quelques secondes.
const MIN_NONCE_LIFETIME: Duration = Duration::from_secs(12);
/// Un modèle demandé dans ce délai garde un stock de nonces prêt (rempli en arrière-plan).
const POOL_HOT_FOR: Duration = Duration::from_secs(5 * 60);
/// Remplissages en arrière-plan au plus par minute : le reste de la limite Chutes
/// (`INSTANCES_PER_MINUTE`) reste aux demandes des clients.
const POOL_REFILLS_PER_MINUTE: usize = 6;
/// On remplit un stock un peu avant qu'il ne devienne inutilisable.
const POOL_REFILL_AHEAD: Duration = Duration::from_secs(5);
const MODELS_CACHE_TTL: Duration = Duration::from_secs(60);
/// Durée de vie d'une preuve partagée. Le client refuse un tour drand de plus de 10 min.
const SHARED_EVIDENCE_TTL: Duration = Duration::from_secs(5 * 60);
/// Instances données à un client : leur preuve est servie pendant cette durée (le client
/// les vérifie juste après les avoir reçues, ou un peu plus tard s'il réessaie).
const OFFERED_FOR: Duration = Duration::from_secs(2 * 60);
/// Stocks de nonces redemandés au plus pour trouver des instances déjà prouvées.
const PROVEN_POOL_TRIES: usize = 2;
/// Réseau drand quicknet et ses relais publics, essayés dans l'ordre.
const DRAND_CHAIN: &str = "52db9ba70e0cc0f6eaf7803dd07447a1f5477735fd3f661792ba94600c84e971";
const DRAND_RELAYS: &[&str] = &[
    "https://api.drand.sh",
    "https://api2.drand.sh",
    "https://drand.cloudflare.com",
];

// ---------------------------------------------------------------------------
// Configuration et état
// ---------------------------------------------------------------------------

struct Config {
    chutes_api_key: String,
    /// Jetons de test : leurs comptes sont ouverts au démarrage (à zéro s'ils sont nouveaux).
    tokens: Vec<String>,
    /// Dossier de la base des soldes.
    data_dir: PathBuf,
    /// Seuil de l'alerte de solde bas, en nano-dollars.
    low_balance: i64,
    /// Jeton d'administration, facultatif. Sans lui, les points d'entrée d'admin sont fermés.
    admin_token: Option<String>,
    addr: SocketAddr,
    /// Origines web autorisées à appeler l'API depuis un navigateur (`MYCEL_CORS_ORIGINS`,
    /// séparées par des virgules) : l'application web et la landing. Vide si la variable est
    /// absente (aucun navigateur) ; `compose.yaml` la remplit avec `app.` et le domaine nu.
    cors_origins: Vec<HeaderValue>,
}

impl Config {
    fn from_env() -> Result<Self, String> {
        let chutes_api_key =
            std::env::var("CHUTES_API_KEY").map_err(|_| "CHUTES_API_KEY manquante".to_string())?;
        let tokens: Vec<String> = std::env::var("MYCEL_TEST_TOKENS")
            .unwrap_or_default()
            .split(',')
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        if tokens.iter().any(|t| t.len() < 32) {
            return Err("MYCEL_TEST_TOKENS : 32 caractères minimum par jeton".into());
        }
        let data_dir = crate::env_set("MYCEL_DATA_DIR")
            .unwrap_or_else(|| "mycel-data".into())
            .into();
        let low_balance_usd: f64 = crate::env_set("MYCEL_LOW_BALANCE_USD")
            .unwrap_or_else(|| "1".into())
            .parse()
            .map_err(|_| "MYCEL_LOW_BALANCE_USD : nombre attendu".to_string())?;
        if !low_balance_usd.is_finite() || low_balance_usd < 0.0 {
            return Err("MYCEL_LOW_BALANCE_USD : nombre positif attendu".into());
        }
        let low_balance = (low_balance_usd * billing::NANO as f64) as i64;
        let addr = crate::env_set("MYCEL_GATEWAY_ADDR")
            .unwrap_or_else(|| "0.0.0.0:8080".into())
            .parse()
            .map_err(|e| format!("MYCEL_GATEWAY_ADDR invalide : {e}"))?;
        let admin_token = std::env::var("MYCEL_ADMIN_TOKEN")
            .ok()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        if admin_token.as_ref().is_some_and(|t| t.len() < 32) {
            return Err("MYCEL_ADMIN_TOKEN : 32 caractères minimum".into());
        }
        let cors_origins = crate::env_set("MYCEL_CORS_ORIGINS")
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|o| !o.is_empty())
            .map(|o| {
                if !(o.starts_with("https://") || o.starts_with("http://127.0.0.1:"))
                    || o.ends_with('/')
                {
                    return Err(format!(
                        "MYCEL_CORS_ORIGINS : « {o} » (https://… sans / final, ou http://127.0.0.1:port)"
                    ));
                }
                HeaderValue::from_str(o).map_err(|_| format!("MYCEL_CORS_ORIGINS : « {o} »"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            chutes_api_key,
            tokens,
            data_dir,
            low_balance,
            admin_token,
            addr,
            cors_origins,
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
    /// Le client vérifie l'attestation avant d'envoyer (une vingtaine de secondes) : on ne
    /// distribue que des nonces qui ont encore assez de temps devant eux.
    fn usable(&self) -> bool {
        Instant::now() + MIN_NONCE_LIFETIME < self.expires_at
            && self.instances.iter().any(|i| !i.nonces.is_empty())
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

/// Preuve partagée d'un chute : réponse JSON prête à servir, et les instances qu'elle couvre.
/// Instances d'un chute données aux clients : identifiant → (moment, clé E2EE).
type OfferedInstances = HashMap<String, (Instant, String)>;

struct SharedEvidence {
    fetched_at: Instant,
    instance_ids: Vec<String>,
    /// Preuve complète (toutes les instances). Chaque client n'en reçoit que la part utile.
    doc: Arc<serde_json::Value>,
}

#[derive(Deserialize, Serialize)]
struct Beacon {
    round: u64,
    signature: String,
}

/// Limites d'un jeton d'accès.
struct TokenLimits {
    requests: std::sync::Mutex<Window>,
    instances: std::sync::Mutex<Window>,
    streams: Arc<tokio::sync::Semaphore>,
}

impl TokenLimits {
    fn new() -> Self {
        Self {
            requests: std::sync::Mutex::new(Window::new(PER_TOKEN_REQUESTS_PER_MINUTE)),
            instances: std::sync::Mutex::new(Window::new(PER_TOKEN_INSTANCES_PER_MINUTE)),
            streams: Arc::new(tokio::sync::Semaphore::new(PER_TOKEN_CONCURRENT_STREAMS)),
        }
    }
}

/// Applique une fenêtre d'un jeton ; refuse avec 429 si elle est pleine.
fn hit(window: &std::sync::Mutex<Window>) -> Result<(), ApiError> {
    window
        .lock()
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal state error"))?
        .try_hit()
        .map_err(ApiError::rate_limited)
}

struct AppState {
    cfg: Config,
    /// Dépôts par adresse unique (USDC Ethereum, USDG Robinhood), si une fabrique est configurée.
    invoices: Option<Arc<invoices::Config>>,
    rates: invoices::RateCache,
    /// Paiement en ZEC ou XMR par service d'échange.
    swaps: swaps::Config,
    /// L'exécuteur de trésorerie, s'il tourne.
    treasury: Option<Arc<executor::Executor>>,
    /// Clés des crédits anonymes.
    credits: Arc<credits::Keys>,
    limits: std::sync::Mutex<HashMap<AccountId, Arc<TokenLimits>>>,
    /// Une seule fenêtre pour tous les comptes pas encore créés : un jeton inventé à chaque
    /// appel ne doit rien laisser en mémoire.
    newcomers: std::sync::Mutex<Window>,
    ledger: Arc<Ledger>,
    prices: Arc<Prices>,
    http: reqwest::Client,
    pools: Mutex<HashMap<String, NoncePool>>,
    /// Modèles demandés récemment (dernière demande) : leur stock est gardé plein.
    hot_pools: std::sync::Mutex<HashMap<String, Instant>>,
    refill_window: Mutex<Window>,
    instances_window: Mutex<Window>,
    evidence_window: Mutex<Window>,
    models_cache: Mutex<Option<(Instant, Bytes)>>,
    /// Dernier échec de Chutes pour le catalogue (on ne retente pas tout de suite).
    catalog_failed_at: std::sync::Mutex<Option<Instant>>,
    shared_evidence: Mutex<HashMap<String, SharedEvidence>>,
    /// Carte du réseau Tor servie à l'application (voir [`tordir`]).
    tordir: Arc<tordir::TorDir>,
    /// Instances données récemment aux clients, par chute : moment et clé E2EE. La preuve
    /// partagée couvre ces instances (le stock de nonces, lui, change chaque minute).
    offered: std::sync::Mutex<HashMap<String, OfferedInstances>>,
    meter: Arc<usage::Meter>,
    /// Ponts Tor des nœuds Mycel (voir [`nodes`]).
    nodes: Arc<nodes::Nodes>,
    node_window: Mutex<Window>,
    /// Mise en relation des navigateurs et des nœuds en mode WebRTC (voir [`rtc`]).
    broker: Arc<rtc::Broker>,
    rtc_window: Mutex<Window>,
    /// Serveur STUN annoncé aux navigateurs et aux nœuds (MYCEL_STUN_URL).
    stun_url: Option<String>,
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
            message: "too many requests, try again later".into(),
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
        Self::new(StatusCode::BAD_GATEWAY, "compute provider unreachable")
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

/// Nonce E2EE émis par Chutes : comme [`is_token`], plus `.` (les nonces émis en contiennent)
/// et `=` (padding). Aucun caractère de contrôle ni séparateur d'en-tête n'est admis.
fn is_e2e_nonce(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'=')
        })
}

fn bearer(headers: &HeaderMap) -> &str {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("")
}

/// Vérifie le jeton d'accès et renvoie le compte. Le jeton n'est jamais gardé : seule son
/// empreinte SHA-256 sert d'identifiant (trouver une empreinte connue revient à deviner le jeton).
fn authorize(state: &AppState, headers: &HeaderMap) -> Result<AccountId, ApiError> {
    let presented = bearer(headers);
    if presented.len() < 32 {
        return Err(ApiError::new(StatusCode::UNAUTHORIZED, "invalid token"));
    }
    // Le jeton du compte, ou l'une de ses clés d'API : même compte, même solde.
    let account = state
        .ledger
        .resolve(&billing::account_id(presented))
        .ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "invalid token"))?;
    hit(&limits_of(state, &account)?.requests)?;
    Ok(account)
}

/// Comme [`authorize`], mais seulement avec le secret du compte lui-même, pas une clé d'API :
/// gérer les clés ou supprimer le compte ne doit pas être possible avec une clé donnée à un
/// serveur.
fn authorize_owner(state: &AppState, headers: &HeaderMap) -> Result<AccountId, ApiError> {
    let account = authorize(state, headers)?;
    if billing::account_id(bearer(headers)) != account {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "an API key cannot do this: use the account itself",
        ));
    }
    Ok(account)
}

/// Comme [`authorize_any`] (le compte peut ne pas exister encore), mais seulement avec le
/// secret du compte lui-même, jamais une clé d'API.
fn authorize_owner_any(state: &AppState, headers: &HeaderMap) -> Result<AccountId, ApiError> {
    let account = authorize_any(state, headers)?;
    if billing::account_id(bearer(headers)) != account {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "an API key cannot do this: use the account itself",
        ));
    }
    Ok(account)
}

/// Comme [`authorize`], mais le compte peut ne pas exister encore : il sera créé par son premier
/// crédit (dépôt payé, jetons déposés). C'est ainsi qu'un nouvel utilisateur ouvre un compte,
/// sans rien donner d'autre qu'un jeton aléatoire qu'il a tiré lui-même.
fn authorize_any(state: &AppState, headers: &HeaderMap) -> Result<AccountId, ApiError> {
    let presented = bearer(headers);
    if !(32..=256).contains(&presented.len()) {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "invalid token (32 to 256 characters)",
        ));
    }
    let hash = billing::account_id(presented);
    match state.ledger.resolve(&hash) {
        Some(account) => {
            hit(&limits_of(state, &account)?.requests)?;
            Ok(account)
        }
        None => {
            hit(&state.newcomers)?;
            Ok(hash)
        }
    }
}

fn limits_of(state: &AppState, account: &AccountId) -> Result<Arc<TokenLimits>, ApiError> {
    let mut limits = state
        .limits
        .lock()
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal state error"))?;
    Ok(limits
        .entry(*account)
        .or_insert_with(|| Arc::new(TokenLimits::new()))
        .clone())
}

fn authorize_admin(state: &AppState, headers: &HeaderMap) -> Result<(), ApiError> {
    let presented = bearer(headers);
    let ok = state
        .cfg
        .admin_token
        .as_ref()
        .is_some_and(|t| bool::from(t.as_bytes().ct_eq(presented.as_bytes())));
    if ok {
        Ok(())
    } else {
        Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "invalid admin token",
        ))
    }
}

/// Enregistrement d'un nœud : signature du portefeuille, puis le nœud est joint pour vérifier.
async fn node_register(
    State(state): State<Shared>,
    Json(req): Json<nodes::Registration>,
) -> Result<Response, ApiError> {
    if let Err(wait) = state.node_window.lock().await.try_hit() {
        return Err(ApiError::rate_limited(wait));
    }
    state
        .nodes
        .register(&req)
        .await
        .map_err(|(status, message)| {
            ApiError::new(
                StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST),
                message,
            )
        })?;
    Ok(Json(serde_json::json!({ "registered": true })).into_response())
}

/// Quelques ponts en ligne, pour le client Tor de l'application (public). `rtc` : des nœuds en
/// mode WebRTC sont présents (le navigateur peut passer par `/mycel/nodes/rtc/offer`).
async fn node_bridges(State(state): State<Shared>) -> Response {
    let registered = state.nodes.rtc_nodes();
    let present = state.broker.present_nodes();
    let rtc = registered.iter().any(|n| present.contains(n));
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({
            "bridges": state.nodes.bridges(),
            "rtc": rtc,
            "stun": state.stun_url,
        })),
    )
        .into_response()
}

#[derive(Deserialize)]
struct RtcPoll {
    node: String,
    secret: String,
    #[serde(default)]
    connections: Option<i64>,
    #[serde(default)]
    bytes: Option<i64>,
}

/// Un nœud demande du travail (attente longue) : il reçoit une offre WebRTC à laquelle répondre,
/// ou rien. L'adresse du nœud vient de Caddy (en-tête posé pour cette route seulement).
async fn rtc_poll(
    State(state): State<Shared>,
    headers: HeaderMap,
    Json(req): Json<RtcPoll>,
) -> Result<Response, ApiError> {
    let node =
        nodes::parse_node_id(&req.node).map_err(|m| ApiError::new(StatusCode::BAD_REQUEST, m))?;
    if req.secret.len() < 32 || req.secret.len() > 128 {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "invalid secret"));
    }
    let ip = headers
        .get("x-mycel-node-ip")
        .and_then(|v| v.to_str().ok())
        .filter(|v| v.parse::<std::net::IpAddr>().is_ok())
        .map(str::to_string);
    let counters = req.connections.zip(req.bytes);
    let registered = state.nodes.secret_hash_of(&node);
    let stun = state.stun_url.clone();
    Ok(
        match state
            .broker
            .poll(&node, &req.secret, registered, ip, counters)
            .await
        {
            rtc::PollResult::Offer(id, offer) => {
                Json(serde_json::json!({ "id": id, "offer": offer, "stun": stun })).into_response()
            }
            rtc::PollResult::Nothing => {
                Json(serde_json::json!({ "id": null, "stun": stun })).into_response()
            }
            rtc::PollResult::Refused => {
                return Err(ApiError::new(
                    StatusCode::FORBIDDEN,
                    "wrong secret for this node",
                ));
            }
        },
    )
}

#[derive(Deserialize)]
struct RtcAnswer {
    node: String,
    secret: String,
    id: u64,
    answer: String,
}

async fn rtc_answer(
    State(state): State<Shared>,
    Json(req): Json<RtcAnswer>,
) -> Result<Response, ApiError> {
    if req.answer.len() > rtc::MAX_SDP {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "answer too large",
        ));
    }
    let node = req.node.to_ascii_uppercase();
    if state.broker.answer(&node, &req.secret, req.id, req.answer) {
        Ok(StatusCode::NO_CONTENT.into_response())
    } else {
        Err(ApiError::new(
            StatusCode::GONE,
            "this offer is no longer waiting",
        ))
    }
}

#[derive(Deserialize)]
struct RtcOffer {
    offer: String,
}

/// Le navigateur envoie son offre WebRTC ; Mycel la passe à un nœud présent et renvoie sa
/// réponse. Ensuite navigateur et nœud se parlent directement.
async fn rtc_offer(
    State(state): State<Shared>,
    Json(req): Json<RtcOffer>,
) -> Result<Response, ApiError> {
    if req.offer.len() > rtc::MAX_SDP {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "offer too large",
        ));
    }
    if let Err(wait) = state.rtc_window.lock().await.try_hit() {
        return Err(ApiError::rate_limited(wait));
    }
    let candidates = state.nodes.rtc_nodes();
    match state.broker.offer(&candidates, req.offer).await {
        Some(answer) => Ok(Json(serde_json::json!({ "answer": answer })).into_response()),
        None => Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "no Mycel node answered",
        )),
    }
}

#[derive(Deserialize)]
struct NodeStatsQuery {
    wallet: String,
}

/// Nœuds d'un portefeuille et leur disponibilité (public : tableau de bord du site).
async fn node_stats(
    State(state): State<Shared>,
    axum::extract::Query(q): axum::extract::Query<NodeStatsQuery>,
) -> Result<Response, ApiError> {
    let wallet = parse_wallet(&q.wallet)?;
    let wallet = format!("{wallet:#x}");
    Ok(Json(serde_json::json!({
        "wallet": wallet,
        "nodes": state.nodes.stats(&wallet),
        "rewards": state.nodes.wallet_rewards(&wallet),
    }))
    .into_response())
}

async fn node_summary(State(state): State<Shared>) -> Response {
    Json(state.nodes.summary()).into_response()
}

/// Récompenses des mineurs : semaine en cours et semaines closes (public).
async fn node_rewards(State(state): State<Shared>) -> Response {
    Json(state.nodes.rewards_overview()).into_response()
}

/// Répartition d'une semaine close, avec racine et preuves de Merkle (public) : elle sert au
/// paiement en jeton et au reversement des frais du jeton.
async fn node_rewards_week(
    State(state): State<Shared>,
    Path(week): Path<i64>,
) -> Result<Response, ApiError> {
    state
        .nodes
        .rewards_week(week)
        .map(|v| Json(v).into_response())
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "this week is not closed yet"))
}

/// Carte du réseau Tor pour l'application (public). Le navigateur la vérifie lui-même.
async fn tor_file(State(state): State<Shared>, Path(file): Path<String>) -> Response {
    let files = state.tordir.files.read().await;
    let body = match file.as_str() {
        "consensus.txt.br" => files.consensus.clone(),
        "microdescriptors.txt.br" => files.microdescriptors.clone(),
        "authority-certs.txt.br" => files.certs.clone(),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    match body {
        Some(b) => (
            [
                (
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/octet-stream"),
                ),
                (
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("public, max-age=600"),
                ),
            ],
            b,
        )
            .into_response(),
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            "Tor directory not loaded yet",
        )
            .into_response(),
    }
}

/// Solde et totaux d'usage du compte présenté.
async fn my_usage(State(state): State<Shared>, headers: HeaderMap) -> Result<Response, ApiError> {
    let account = authorize(&state, &headers)?;
    let (balance, available) = state.ledger.balance(&account).unwrap_or_default();
    Ok(Json(serde_json::json!({
        "balance_usd": billing::nano_to_usd(balance),
        "available_usd": billing::nano_to_usd(available),
        "low": balance < state.cfg.low_balance,
        "since_restart": state.meter.totals(&account),
        "free_next_at": state.ledger.free_next_at(&account),
    }))
    .into_response())
}

/// Essai gratuit : complète le solde du compte (créé au besoin) jusqu'à quelques réponses, au
/// plus toutes les 48 h, dans un budget quotidien commun à tous.
async fn claim_free(State(state): State<Shared>, headers: HeaderMap) -> Result<Response, ApiError> {
    let account = authorize_any(&state, &headers)?;
    let now = invoices::unix_now();
    let granted = match state.ledger.claim_free(&account, now) {
        Ok(g) => g,
        Err(billing::FreeError::NotNeeded) => 0,
        Err(billing::FreeError::NotYet(next)) => {
            return Err(ApiError {
                status: StatusCode::TOO_MANY_REQUESTS,
                message: format!("free trial already used: available again at {next} (Unix time)"),
                retry_after: Some(Duration::from_secs(next.saturating_sub(now))),
            });
        }
        Err(billing::FreeError::Exhausted) => {
            return Err(ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "today's free trial budget is used up: come back tomorrow, or top up",
            ));
        }
        Err(billing::FreeError::Internal) => {
            return Err(ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "balance database error",
            ));
        }
    };
    let (balance, _) = state.ledger.balance(&account).unwrap_or_default();
    Ok(Json(serde_json::json!({
        "granted_usd": billing::nano_to_usd(granted),
        "balance_usd": billing::nano_to_usd(balance),
        "free_next_at": state.ledger.free_next_at(&account),
    }))
    .into_response())
}

#[derive(Deserialize)]
struct NewKey {
    label: String,
}

/// Nouvelle clé d'API : affichée une seule fois, on n'en garde que l'empreinte.
async fn create_key(
    State(state): State<Shared>,
    headers: HeaderMap,
    Json(req): Json<NewKey>,
) -> Result<Response, ApiError> {
    let account = authorize_owner(&state, &headers)?;
    let label: String = req
        .label
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(40)
        .collect();
    if label.is_empty() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "give the key a name",
        ));
    }
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw)
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "randomness unavailable"))?;
    let key = format!("mk_{}", hex::encode(raw));
    let hash = billing::account_id(&key);
    let created = state
        .ledger
        .create_api_key(&account, &hash, &label, invoices::unix_now())
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "balance database error"))?;
    if !created {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            format!("{} keys per account at most", billing::MAX_API_KEYS),
        ));
    }
    Ok(Json(serde_json::json!({
        "key": key,
        "id": hex::encode(&hash[..8]),
        "label": label,
    }))
    .into_response())
}

async fn list_keys(State(state): State<Shared>, headers: HeaderMap) -> Result<Response, ApiError> {
    let account = authorize_owner(&state, &headers)?;
    let keys: Vec<serde_json::Value> = state
        .ledger
        .list_api_keys(&account)
        .into_iter()
        .map(|(id, label, created_at)| serde_json::json!({"id": id, "label": label, "created_at": created_at}))
        .collect();
    Ok(Json(serde_json::json!({ "keys": keys })).into_response())
}

#[derive(Deserialize)]
struct KeyId {
    id: String,
}

async fn revoke_key(
    State(state): State<Shared>,
    headers: HeaderMap,
    Json(req): Json<KeyId>,
) -> Result<Response, ApiError> {
    let account = authorize_owner(&state, &headers)?;
    let found = state
        .ledger
        .revoke_api_key(&account, &req.id)
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "balance database error"))?;
    if !found {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "key not found"));
    }
    Ok(Json(serde_json::json!({ "revoked": req.id })).into_response())
}

#[derive(Deserialize)]
struct DeleteAccount {
    /// Doit valoir « DELETE » : on ne supprime pas un compte par accident.
    confirm: String,
}

/// Supprime le compte, ses clés d'API et son essai gratuit. Le solde restant est perdu : l'app
/// propose d'abord de le retirer en crédits anonymes.
async fn delete_account(
    State(state): State<Shared>,
    headers: HeaderMap,
    Json(req): Json<DeleteAccount>,
) -> Result<Response, ApiError> {
    let account = authorize_owner(&state, &headers)?;
    if req.confirm != "DELETE" {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "confirm with \"DELETE\"",
        ));
    }
    let forfeited = state.ledger.delete_account(&account).map_err(|e| match e {
        HoldError::InsufficientBalance => {
            ApiError::new(StatusCode::CONFLICT, "an answer is in progress: try again")
        }
        HoldError::UnknownAccount => ApiError::new(StatusCode::NOT_FOUND, "account not found"),
        HoldError::Internal => {
            ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "balance database error")
        }
    })?;
    Ok(Json(
        serde_json::json!({ "deleted": true, "forfeited_usd": billing::nano_to_usd(forfeited) }),
    )
    .into_response())
}

/// Rapprochement avec Chutes : facteurs de correction, dernières heures, solde du compte,
/// prix appliqués. Ne contient que des cumuls tous utilisateurs confondus.
async fn admin_reconciliation(
    State(state): State<Shared>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    authorize_admin(&state, &headers)?;
    let mut snap = state.meter.admin_snapshot();
    snap["prices"] = serde_json::to_value(state.prices.snapshot()).unwrap_or_default();
    snap["to_convert_usd"] = serde_json::json!(billing::nano_to_usd(
        state.ledger.counter(billing::TO_CONVERT)
    ));
    Ok(Json(snap).into_response())
}

#[derive(Deserialize)]
struct CreditRequest {
    /// Empreinte du jeton d'accès, `hex(SHA256(jeton))`.
    account: String,
    /// Montant en dollars ; négatif pour corriger.
    amount_usd: f64,
}

/// Crédite un compte, en l'ouvrant au besoin. En attendant les dépôts et les crédits anonymes.
async fn admin_credit(
    State(state): State<Shared>,
    headers: HeaderMap,
    Json(req): Json<CreditRequest>,
) -> Result<Response, ApiError> {
    authorize_admin(&state, &headers)?;
    let account: AccountId = hex::decode(&req.account)
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| ApiError::new(StatusCode::BAD_REQUEST, "account: 64 hex characters"))?;
    if !req.amount_usd.is_finite() || req.amount_usd.abs() > 1_000_000.0 {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "invalid amount"));
    }
    let amount = (req.amount_usd * billing::NANO as f64).round() as i64;
    let balance = state
        .ledger
        .credit(&account, amount)
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "balance database error"))?;
    Ok(Json(serde_json::json!({ "balance_usd": billing::nano_to_usd(balance) })).into_response())
}

/// Moyens de paiement acceptés et limites. Public : rien de personnel. Les adresses de dépôt
/// sont créées à la demande, une par devis (`POST /mycel/deposit/quote`).
async fn deposit_info(State(state): State<Shared>) -> Result<Response, ApiError> {
    let cfg = state
        .invoices
        .as_ref()
        .ok_or_else(|| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "deposits are disabled"))?;
    let mut methods: Vec<serde_json::Value> = cfg
        .chains
        .iter()
        .map(|c| {
            serde_json::json!({
                "method": c.method.id(),
                "chain_id": c.method.chain_id(),
                "token": c.method.token(),
                "symbol": c.method.symbol(),
                "quote_ttl_secs": invoices::QUOTE_TTL_SECS,
            })
        })
        .collect();
    // ZEC et XMR passent par un échange qui livre de l'USDC Ethereum à l'adresse du devis.
    if cfg.chain(invoices::Method::EthereumUsdc).is_some() {
        for a in [swaps::Asset::Zec, swaps::Asset::Xmr] {
            if state.swaps.available(a) {
                methods.push(serde_json::json!({
                    "method": a,
                    "symbol": a.symbol(),
                    "via": "échange vers USDC Ethereum",
                    "max_swap_fee_share": swaps::MAX_SWAP_FEE_SHARE,
                    "quote_ttl_secs": swaps::SWAP_QUOTE_TTL_SECS,
                }));
            }
        }
    }
    Ok(Json(serde_json::json!({
        "methods": methods,
        "autorefill": state.treasury.as_ref().filter(|t| !t.cfg.dry_run).and_then(|t| t.cfg.autorefill).map(|a| a.to_string()),
        "min_credit_usd": invoices::MIN_CREDIT_USD,
        "max_credit_usd": invoices::MAX_CREDIT_USD,
    }))
    .into_response())
}

// ---------------------------------------------------------------------------
// Crédits anonymes
// ---------------------------------------------------------------------------

/// Clés publiques des crédits anonymes, une par valeur, et l'empreinte du jeu. Le client
/// compare l'empreinte à celle publiée : la même pour tout le monde.
async fn credit_keys(State(state): State<Shared>) -> Response {
    Json(serde_json::json!({
        "keys": state.credits.infos,
        "fingerprint": state.credits.fingerprint,
        "max_tokens_per_request": mycel_credits::MAX_TOKENS_PER_REQUEST,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct IssueRequest {
    /// 16 octets aléatoires en hex, tirés par le client : renvoyer la même demande après une
    /// réponse perdue rend les mêmes signatures sans débiter deux fois.
    request_id: String,
    blinded: Vec<mycel_credits::BlindRequest>,
}

/// Retrait : débite le compte et signe à l'aveugle. La passerelle voit le montant, jamais les
/// jetons qui en sortiront.
async fn credit_issue(
    State(state): State<Shared>,
    headers: HeaderMap,
    Json(req): Json<IssueRequest>,
) -> Result<Response, ApiError> {
    // Le titulaire seulement : avec une clé d'API, on pourrait vider tout le compte en crédits
    // anonymes intraçables (comme la gestion des clés et la suppression du compte).
    let account = authorize_owner(&state, &headers)?;
    let request_id: [u8; 16] = hex::decode(&req.request_id)
        .ok()
        .and_then(|v| v.try_into().ok())
        .ok_or_else(|| ApiError::new(StatusCode::BAD_REQUEST, "request_id: 32 hex characters"))?;
    if req.blinded.is_empty() || req.blinded.len() > mycel_credits::MAX_TOKENS_PER_REQUEST {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            format!(
                "1 to {} tokens per withdrawal",
                mycel_credits::MAX_TOKENS_PER_REQUEST
            ),
        ));
    }
    if let Some(b) = req
        .blinded
        .iter()
        .find(|b| !mycel_credits::DENOMS_CENTS.contains(&b.d))
    {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            format!("unknown value: {}", b.d),
        ));
    }
    let cents: u64 = req.blinded.iter().map(|b| b.d).sum();
    let amount = cents as i64 * mycel_credits::NANO_PER_CENT;
    let st = state.clone();
    let blinded = req.blinded;
    // La signature RSA prend du calcul : hors des fils de l'exécuteur asynchrone.
    let res = tokio::task::spawn_blocking(move || {
        st.ledger
            .issue_credits(&account, &request_id, amount, invoices::unix_now(), || {
                let sigs = blinded
                    .iter()
                    .map(|b| st.credits.secret.sign(b))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| e.to_string())?;
                serde_json::to_string(&sigs).map_err(|e| e.to_string())
            })
    })
    .await
    .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "signature"))?;
    let response = res.map_err(|e| match e {
        billing::IssueError::UnknownAccount => {
            ApiError::new(StatusCode::UNAUTHORIZED, "invalid token")
        }
        billing::IssueError::InsufficientBalance => {
            ApiError::new(StatusCode::PAYMENT_REQUIRED, "insufficient balance")
        }
        billing::IssueError::Invalid => ApiError::new(
            StatusCode::CONFLICT,
            "request_id already used: draw a new one",
        ),
        billing::IssueError::Signing(m) => ApiError::new(StatusCode::BAD_REQUEST, m),
        billing::IssueError::Internal => {
            ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "balance database error")
        }
    })?;
    let signatures: serde_json::Value = serde_json::from_str(&response).map_err(|_| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "unreadable cached response",
        )
    })?;
    let balance = state.ledger.balance(&account).map_or(0, |b| b.0);
    Ok(Json(serde_json::json!({
        "signatures": signatures,
        "balance_usd": billing::nano_to_usd(balance),
    }))
    .into_response())
}

#[derive(Deserialize)]
struct RedeemRequest {
    tokens: Vec<mycel_credits::Token>,
}

/// Dépôt de jetons sur le compte présenté, créé au besoin. Tout ou rien : un seul jeton refusé
/// annule le dépôt, et sa position est donnée pour que le client le retire.
async fn credit_redeem(
    State(state): State<Shared>,
    headers: HeaderMap,
    Json(req): Json<RedeemRequest>,
) -> Result<Response, ApiError> {
    let account = authorize_any(&state, &headers)?;
    if req.tokens.is_empty() || req.tokens.len() > mycel_credits::MAX_TOKENS_PER_REQUEST {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            format!(
                "1 to {} tokens per deposit",
                mycel_credits::MAX_TOKENS_PER_REQUEST
            ),
        ));
    }
    let spent = req
        .tokens
        .iter()
        .enumerate()
        .map(|(i, t)| {
            state
                .credits
                .public
                .verify(t)
                .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, format!("token {i}: {e}")))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let amount = mycel_credits::total_cents(&req.tokens) as i64 * mycel_credits::NANO_PER_CENT;
    let balance = state
        .ledger
        .redeem_credits(&account, &spent, amount)
        .map_err(|e| match e {
            billing::RedeemError::AlreadySpent(i) => {
                ApiError::new(StatusCode::CONFLICT, format!("token {i} already spent"))
            }
            billing::RedeemError::Internal => {
                ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "balance database error")
            }
        })?;
    Ok(Json(serde_json::json!({
        "credited_usd": billing::nano_to_usd(amount),
        "balance_usd": billing::nano_to_usd(balance),
    }))
    .into_response())
}

#[derive(Deserialize)]
struct QuoteRequest {
    method: String,
    credit_usd: f64,
    /// Adresse ZEC ou XMR où le service d'échange rembourse en cas d'échec (ZEC : requise par
    /// NEAR Intents).
    refund_address: Option<String>,
}

/// Devis de dépôt : combien envoyer, et à quelle adresse (neuve, pour ce seul dépôt).
async fn deposit_quote(
    State(state): State<Shared>,
    headers: HeaderMap,
    Json(req): Json<QuoteRequest>,
) -> Result<Response, ApiError> {
    let account = authorize_any(&state, &headers)?;
    let cfg = state
        .invoices
        .as_ref()
        .ok_or_else(|| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "deposits are disabled"))?;
    // ZEC et XMR : un devis USDC Ethereum ordinaire, payé par un service d'échange.
    let swap = swaps::Asset::parse(&req.method);
    let (method, ttl) = match (invoices::Method::parse(&req.method), swap) {
        (Some(m), _) => (m, invoices::QUOTE_TTL_SECS),
        (None, Some(a)) if state.swaps.available(a) => {
            (invoices::Method::EthereumUsdc, swaps::SWAP_QUOTE_TTL_SECS)
        }
        (None, Some(_)) => {
            return Err(ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "this payment method is not enabled",
            ));
        }
        (None, None) => {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "unknown method: ethereum:usdc, robinhood:usdg, zcash:zec or monero:xmr",
            ));
        }
    };
    let q = invoices::quote(
        &state.http,
        cfg,
        &state.rates,
        &state.ledger,
        &account,
        method,
        req.credit_usd,
        ttl,
        None,
    )
    .await
    .map_err(quote_error)?;
    let Some(asset) = swap else {
        return Ok(Json(q).into_response());
    };
    deposit_quote_swap(&state, asset, q, req.refund_address.as_deref()).await
}

fn quote_error(e: invoices::QuoteError) -> ApiError {
    match e {
        invoices::QuoteError::Disabled => ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "this payment method is not enabled",
        ),
        invoices::QuoteError::Invalid(_) => ApiError::new(
            StatusCode::BAD_REQUEST,
            format!(
                "credit must be between ${} and ${}",
                invoices::MIN_CREDIT_USD,
                invoices::MAX_CREDIT_USD
            ),
        ),
        invoices::QuoteError::Rates => ApiError::new(
            StatusCode::BAD_GATEWAY,
            "conversion prices unavailable, try again in a moment",
        ),
        invoices::QuoteError::Storage => {
            ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "balance database error")
        }
        invoices::QuoteError::TooMany => ApiError {
            status: StatusCode::TOO_MANY_REQUESTS,
            message: format!(
                "too many open quotes ({} per account at most): pay one or wait for it to expire",
                billing::MAX_OPEN_QUOTES_PER_ACCOUNT
            ),
            retry_after: Some(Duration::from_secs(invoices::QUOTE_TTL_SECS)),
        },
    }
}

/// ZEC et XMR : le devis USDC est payé par un service d'échange.
async fn deposit_quote_swap(
    state: &AppState,
    asset: swaps::Asset,
    q: invoices::Quote,
    refund_address: Option<&str>,
) -> Result<Response, ApiError> {
    let units: u128 = q.send_units.parse().unwrap_or(0);
    let pay_with = swaps::create(
        &state.http,
        &state.swaps,
        asset,
        &q.address,
        units,
        refund_address,
        q.expires_at,
    )
    .await;
    match pay_with {
        Ok(p) => {
            let mut v = serde_json::to_value(&q)
                .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "quote error"))?;
            v["pay_with"] = serde_json::to_value(&p)
                .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "quote error"))?;
            Ok(Json(v).into_response())
        }
        Err(e) => {
            // Le devis USDC ne servira pas : on le retire pour ne pas bloquer le compte.
            if let Some(id) = hex::decode(&q.invoice)
                .ok()
                .and_then(|b| <[u8; 16]>::try_from(b).ok())
            {
                state.ledger.forget_invoice(&id);
            }
            Err(match e {
                swaps::SwapError::Invalid(m) => ApiError::new(StatusCode::BAD_REQUEST, m),
                swaps::SwapError::Unavailable(m) => ApiError::new(
                    StatusCode::BAD_GATEWAY,
                    format!("{} swap unavailable: {m}", asset.symbol()),
                ),
            })
        }
    }
}

// ---------------------------------------------------------------------------
// Recharge automatique (facultative)
// ---------------------------------------------------------------------------

/// Message que le wallet signe pour se relier à un compte qui paie. Il nomme le compte : une
/// signature ne peut servir qu'à lui.
fn autorefill_message(account: &AccountId) -> String {
    format!(
        "Mycel auto-refill\n\nAllow Mycel to top up this account from this wallet, only within \
         the limits I set on the MycelAutoRefill contract.\n\nAccount: {}",
        hex::encode(account)
    )
}

/// L'exécuteur, s'il peut prélever (contrat configuré, pas en simulation).
fn autorefill_executor(state: &AppState) -> Result<&Arc<executor::Executor>, ApiError> {
    state
        .treasury
        .as_ref()
        .filter(|t| t.cfg.autorefill.is_some() && !t.cfg.dry_run)
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "automatic refill unavailable",
            )
        })
}

fn parse_wallet(s: &str) -> Result<alloy::primitives::Address, ApiError> {
    s.trim()
        .parse()
        .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid wallet address"))
}

/// Ce qu'il faut pour configurer la recharge : contrat, jeton, et le message à signer.
async fn autorefill_info(
    State(state): State<Shared>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let account = authorize_owner_any(&state, &headers)?;
    let ex = autorefill_executor(&state)?;
    Ok(Json(serde_json::json!({
        "contract": ex.cfg.autorefill.map(|a| a.to_string()),
        "chain_id": 1,
        "token": invoices::Method::EthereumUsdc.token(),
        "message": autorefill_message(&account),
    }))
    .into_response())
}

#[derive(Deserialize)]
struct LinkRequest {
    wallet: String,
    /// Signature `personal_sign` de [`autorefill_message`].
    signature: String,
}

async fn autorefill_link(
    State(state): State<Shared>,
    headers: HeaderMap,
    Json(req): Json<LinkRequest>,
) -> Result<Response, ApiError> {
    let account = authorize_owner_any(&state, &headers)?;
    autorefill_executor(&state)?;
    let wallet = parse_wallet(&req.wallet)?;
    let sig: alloy::primitives::Signature = req
        .signature
        .trim()
        .parse()
        .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid signature"))?;
    let signer = sig
        .recover_address_from_msg(autorefill_message(&account))
        .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid signature"))?;
    if signer != wallet {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "the signature does not come from this wallet",
        ));
    }
    state
        .ledger
        .link_autorefill(&wallet.0.0, &account)
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "balance database error"))?;
    Ok(Json(serde_json::json!({ "linked": wallet.to_string() })).into_response())
}

#[derive(Deserialize)]
struct WalletOnly {
    wallet: String,
}

async fn autorefill_unlink(
    State(state): State<Shared>,
    headers: HeaderMap,
    Json(req): Json<WalletOnly>,
) -> Result<Response, ApiError> {
    let account = authorize_owner_any(&state, &headers)?;
    let wallet = parse_wallet(&req.wallet)?;
    let removed = state.ledger.unlink_autorefill(&wallet.0.0, &account);
    Ok(Json(serde_json::json!({ "unlinked": removed })).into_response())
}

#[derive(Deserialize)]
struct PullRequest {
    wallet: String,
    credit_usd: f64,
}

/// Prélève une recharge sur le wallet relié, dans les limites de sa règle : un devis USDC
/// ordinaire dont l'adresse est celle que le contrat impose, crédité comme les autres.
async fn autorefill_pull(
    State(state): State<Shared>,
    headers: HeaderMap,
    Json(req): Json<PullRequest>,
) -> Result<Response, ApiError> {
    let account = authorize_owner_any(&state, &headers)?;
    let ex = autorefill_executor(&state)?;
    let cfg = state
        .invoices
        .as_ref()
        .ok_or_else(|| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "deposits are disabled"))?;
    let wallet = parse_wallet(&req.wallet)?;
    if state.ledger.autorefill_account(&wallet.0.0) != Some(account) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "this wallet is not linked to this account",
        ));
    }
    // Un prélèvement à la fois : le sel de l'adresse avance à chaque prélèvement.
    let _busy = tokio::time::timeout(Duration::from_secs(60), ex.busy.lock())
        .await
        .map_err(|_| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "busy, try again"))?;
    let (salt, available) = ex
        .autorefill_state(wallet)
        .await
        .map_err(|m| ApiError::new(StatusCode::CONFLICT, m))?;
    let q = invoices::quote(
        &state.http,
        cfg,
        &state.rates,
        &state.ledger,
        &account,
        invoices::Method::EthereumUsdc,
        req.credit_usd,
        invoices::QUOTE_TTL_SECS,
        Some(salt),
    )
    .await
    .map_err(quote_error)?;
    let invoice: Option<[u8; 16]> = hex::decode(&q.invoice).ok().and_then(|b| b.try_into().ok());
    let forget = || {
        if let Some(id) = &invoice {
            state.ledger.forget_invoice(id);
        }
    };
    let units: alloy::primitives::U256 = q.send_units.parse().unwrap_or_default();
    if units.is_zero() || units > available {
        forget();
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "your auto-refill limits are reached for now (amount, interval or daily cap)",
        ));
    }
    match ex.autorefill_pull(wallet, units).await {
        Ok(tx) => {
            let mut v = serde_json::to_value(&q)
                .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "quote error"))?;
            v["tx"] = serde_json::json!(tx);
            Ok(Json(v).into_response())
        }
        Err(m) => {
            // Le sel n'a pas avancé : rien n'a été prélevé, le devis ne servira pas. S'il a
            // avancé (réponse perdue), le devis reste surveillé et sera crédité.
            if matches!(ex.autorefill_state(wallet).await, Ok((s, _)) if s == salt) {
                forget();
            }
            Err(ApiError::new(StatusCode::BAD_GATEWAY, m))
        }
    }
}

/// État d'un dépôt par adresse unique.
async fn deposit_quote_status(
    State(state): State<Shared>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let account = authorize_any(&state, &headers)?;
    let id: [u8; 16] = hex::decode(&id)
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| ApiError::new(StatusCode::BAD_REQUEST, "invalid identifier"))?;
    let status = state
        .ledger
        .invoice_status(&id, &account)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "unknown deposit"))?;
    let (balance, _) = state.ledger.balance(&account).unwrap_or_default();
    Ok(Json(serde_json::json!({
        "status": status,
        "balance_usd": billing::nano_to_usd(balance),
    }))
    .into_response())
}

/// Trésorerie : adresses, part Chutes à convertir, historique des opérations.
async fn admin_treasury(
    State(state): State<Shared>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    authorize_admin(&state, &headers)?;
    Ok(Json(serde_json::json!({
        "hot_wallet": state.treasury.as_ref().map(|t| t.cfg.hot.to_string()),
        "cold_treasury": state.treasury.as_ref().map(|t| t.cfg.cold.to_string()),
        "tao_wallet": state.treasury.as_ref().and_then(|t| t.cfg.tao_wallet.clone()),
        "dry_run": state.treasury.as_ref().map(|t| t.cfg.dry_run),
        "to_convert_usd": billing::nano_to_usd(state.ledger.counter(billing::TO_CONVERT)),
        "user_balances_usd": billing::nano_to_usd(state.ledger.total_balances()),
        "log": state.ledger.treasury_log(200),
    }))
    .into_response())
}

#[derive(Deserialize, Default)]
struct ConvertRequest {
    /// Montant en dollars ; par défaut, la part Chutes due.
    usd: Option<f64>,
    /// Coût de conversion accepté, en points de base (300 par défaut, 1000 au plus).
    max_bps: Option<i64>,
}

/// Balayage forcé des dépôts dont le devis a expiré, sans attendre la fin du délai de grâce.
async fn admin_treasury_sweep(
    State(state): State<Shared>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    authorize_admin(&state, &headers)?;
    let ex = state
        .treasury
        .as_ref()
        .ok_or_else(|| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "executor stopped"))?;
    let n = ex
        .sweep_now()
        .await
        .map_err(|m| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, m))?;
    Ok(Json(serde_json::json!({
        "grace_ended": n,
        "dry_run": ex.cfg.dry_run,
        "log": state.ledger.treasury_log(5),
    }))
    .into_response())
}

/// Conversion forcée d'USDC en TAO, sans attendre un lot (admin).
async fn admin_treasury_convert(
    State(state): State<Shared>,
    headers: HeaderMap,
    body: Option<Json<ConvertRequest>>,
) -> Result<Response, ApiError> {
    authorize_admin(&state, &headers)?;
    let ex = state
        .treasury
        .as_ref()
        .ok_or_else(|| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "executor stopped"))?;
    let req = body.map(|b| b.0).unwrap_or_default();
    let amount = ex
        .convert_now(req.usd, req.max_bps)
        .await
        .map_err(|m| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, m))?;
    Ok(Json(serde_json::json!({
        "converted": amount,
        "dry_run": ex.cfg.dry_run,
        "log": state.ledger.treasury_log(5),
    }))
    .into_response())
}

/// Cumuls par jour, tous utilisateurs confondus : la base du partage avec les mineurs.
async fn admin_epochs(
    State(state): State<Shared>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    authorize_admin(&state, &headers)?;
    let epochs: Vec<serde_json::Value> = state
        .ledger
        .epochs(90)
        .into_iter()
        .map(|e| {
            serde_json::json!({
                "epoch": e.epoch,
                "day_start": e.epoch * billing::EPOCH_SECS,
                "requests": e.requests,
                "revenue_usd": billing::nano_to_usd(e.revenue),
                "chutes_usd": billing::nano_to_usd(e.chutes),
                "mycel_usd": billing::nano_to_usd(e.mycel),
                "miners_usd": billing::nano_to_usd(e.miners),
            })
        })
        .collect();
    Ok(Json(serde_json::json!({ "epochs": epochs })).into_response())
}

/// Relaie une réponse amont telle quelle (statut + type de contenu + corps).
/// Erreur de Chutes, renvoyée au client **sans son contenu** : le message de Chutes parle du
/// compte Chutes de Mycel (solde, identifiants, état interne), pas de l'utilisateur. Un problème
/// de ce compte (402, 401, 403) devient « service indisponible » : jamais un faux « solde
/// insuffisant » qui ferait croire à l'utilisateur que c'est le sien.
async fn passthrough(resp: reqwest::Response) -> Result<Response, ApiError> {
    let code = resp.status().as_u16();
    let retry_after = resp
        .headers()
        .get(header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .map(|s| Duration::from_secs(s.min(600)));
    let (status, message) = upstream_error(code);
    Err(ApiError {
        status,
        message: message.into(),
        retry_after,
    })
}

fn upstream_error(code: u16) -> (StatusCode, &'static str) {
    match code {
        401..=403 => (
            StatusCode::SERVICE_UNAVAILABLE,
            "service temporarily unavailable",
        ),
        404 => (StatusCode::NOT_FOUND, "not found at the compute provider"),
        429 => (
            StatusCode::TOO_MANY_REQUESTS,
            "compute provider busy, try again",
        ),
        400..=499 => (
            StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST),
            "request refused by the compute provider",
        ),
        _ => (StatusCode::BAD_GATEWAY, "compute provider unavailable"),
    }
}

// ---------------------------------------------------------------------------
// Points d'entrée
// ---------------------------------------------------------------------------

async fn health() -> &'static str {
    "ok"
}

/// Catalogue Chutes, gardé [`MODELS_CACHE_TTL`]. `Err(réponse)` : Chutes a refusé.
///
/// Le catalogue public est joignable sans compte : quand Chutes échoue, on sert la dernière
/// liste valide, et on ne retente pas Chutes plus d'une fois par [`CATALOG_RETRY`] (sinon chaque
/// visiteur relancerait un appel avec notre clé pendant une panne ou une limite de débit).
async fn catalog(state: &AppState) -> Result<Result<Bytes, Response>, ApiError> {
    let mut cache = state.models_cache.lock().await;
    if let Some((at, body)) = cache.as_ref()
        && at.elapsed() < MODELS_CACHE_TTL
    {
        return Ok(Ok(body.clone()));
    }
    let stale = cache.as_ref().map(|(_, b)| b.clone());
    let backing_off = state
        .catalog_failed_at
        .lock()
        .ok()
        .and_then(|t| *t)
        .is_some_and(|t| t.elapsed() < CATALOG_RETRY);
    if backing_off {
        return match stale {
            Some(b) => Ok(Ok(b)),
            None => Err(ApiError::new(
                StatusCode::BAD_GATEWAY,
                "model catalog unavailable",
            )),
        };
    }
    let failed = |state: &AppState| {
        if let Ok(mut t) = state.catalog_failed_at.lock() {
            *t = Some(Instant::now());
        }
    };
    let resp = match state
        .http
        .get(format!("{CHUTES_LLM}/v1/models"))
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => r,
        Ok(r) => {
            failed(state);
            return match stale {
                Some(b) => Ok(Ok(b)),
                None => Ok(Err(passthrough(r).await?)),
            };
        }
        Err(e) => {
            failed(state);
            return match stale {
                Some(b) => Ok(Ok(b)),
                None => Err(e.into()),
            };
        }
    };
    let body = resp.bytes().await?;
    if let Ok(doc) = serde_json::from_slice::<serde_json::Value>(&body) {
        state.prices.update_from_models(&doc);
    }
    *cache = Some((Instant::now(), body.clone()));
    Ok(Ok(body))
}

async fn models(State(state): State<Shared>, headers: HeaderMap) -> Result<Response, ApiError> {
    authorize(&state, &headers)?;
    Ok(match catalog(&state).await? {
        Ok(body) => ([(header::CONTENT_TYPE, "application/json")], body).into_response(),
        Err(resp) => resp,
    })
}

/// Catalogue public (site, application avant connexion) : seulement les modèles qui tournent
/// dans une enclave, avec le prix Mycel par million de jetons. Rien de personnel.
async fn public_models(State(state): State<Shared>) -> Result<Response, ApiError> {
    let body = match catalog(&state).await? {
        Ok(b) => b,
        Err(_) => {
            return Err(ApiError::new(
                StatusCode::BAD_GATEWAY,
                "model catalog unavailable",
            ));
        }
    };
    let doc: serde_json::Value = serde_json::from_slice(&body)
        .map_err(|_| ApiError::new(StatusCode::BAD_GATEWAY, "unreadable model catalog"))?;
    let models: Vec<serde_json::Value> = doc["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["confidential_compute"].as_bool() == Some(true))
        .filter_map(|m| {
            let price = billing::Price::from_chutes(
                m["pricing"]["prompt"].as_f64()?,
                m["pricing"]["completion"].as_f64()?,
            )?;
            // nano-dollars par jeton → dollars par million de jetons, arrondi au-dessus à quatre
            // décimales : le prix affiché n'est jamais inférieur au prix facturé.
            let per_m = |nano: f64| (nano * price.multiplier / 1000.0 * 10_000.0).ceil() / 10_000.0;
            Some(serde_json::json!({
                "id": m["id"],
                "chute_id": m["chute_id"],
                "context_length": m["context_length"],
                "max_output_length": m["max_output_length"],
                "input_modalities": m["input_modalities"],
                "features": m["supported_features"],
                "quantization": m["quantization"],
                // Dépôt des poids ouverts (Hugging Face).
                "root": m["root"],
                "output_modalities": m["output_modalities"],
                "price_usd_per_million": {
                    "input": per_m(price.chutes_in),
                    "output": per_m(price.chutes_out),
                },
            }))
        })
        .collect();
    Ok(Json(serde_json::json!({ "models": models })).into_response())
}

async fn e2e_instances(
    State(state): State<Shared>,
    Path(chute_id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let account = authorize(&state, &headers)?;
    hit(&limits_of(&state, &account)?.instances)?;
    if !is_uuid(&chute_id) {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "invalid chute_id"));
    }

    if let Ok(mut hot) = state.hot_pools.lock() {
        hot.insert(chute_id.clone(), Instant::now());
    }
    // Instances que couvre la preuve partagée en cache. Chutes échoue à prouver une partie de
    // ses instances, et son stock de nonces en tire 5 au hasard à chaque fois : sans ce tri, un
    // client recevait souvent 5 instances sans preuve, et rien ne pouvait partir. Jamais
    // d'attente ici : si la preuve est en cours de renouvellement, on s'en passe.
    let cached: Option<(Arc<serde_json::Value>, std::collections::HashSet<String>)> =
        state.shared_evidence.try_lock().ok().and_then(|cache| {
            cache
                .get(&chute_id)
                .filter(|e| e.fetched_at.elapsed() < SHARED_EVIDENCE_TTL)
                .map(|e| (e.doc.clone(), e.instance_ids.iter().cloned().collect()))
        });
    let proven = cached.as_ref().map(|(_, ids)| ids);
    let covered = |pool: &NoncePool| {
        proven.as_ref().is_none_or(|p| {
            pool.instances
                .iter()
                .any(|i| !i.nonces.is_empty() && p.contains(&i.instance_id))
        })
    };

    // Le verrou des stocks n'est jamais gardé pendant un appel à Chutes : il est commun à tous
    // les modèles, et une réponse lente bloquerait tout le monde.
    let mut tries = 0;
    loop {
        let (usable, ok) = {
            let pools = state.pools.lock().await;
            let pool = pools.get(&chute_id);
            (
                pool.is_some_and(NoncePool::usable),
                pool.is_some_and(|p| p.usable() && covered(p)),
            )
        };
        if ok || (usable && tries > PROVEN_POOL_TRIES) {
            break;
        }
        tries += 1;
        if state.instances_window.lock().await.try_hit().is_err() {
            if usable {
                break;
            }
            return Err(ApiError::rate_limited(Duration::from_secs(5)));
        }
        match fetch_pool(&state, &chute_id).await? {
            // Un stock qui couvre mieux remplace l'actuel ; sinon on garde celui qu'on a.
            Ok(pool) if covered(&pool) || !usable => {
                state.pools.lock().await.insert(chute_id.clone(), pool);
            }
            Ok(_) => {}
            Err(resp) if !usable => return passthrough(resp).await,
            Err(_) => break,
        }
        if !usable && tries > PROVEN_POOL_TRIES {
            break;
        }
    }
    let mut pools = state.pools.lock().await;
    let Some(pool) = pools.get_mut(&chute_id).filter(|p| p.usable()) else {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "no instance available right now",
        ));
    };

    // Chaque client reçoit au plus un nonce par instance : un nonce n'est jamais donné deux fois.
    // Les instances prouvées d'abord ; toutes s'il n'y en a aucune (la preuve peut avoir changé).
    let expires_in = pool
        .expires_at
        .saturating_duration_since(Instant::now())
        .as_secs();
    let only_proven = proven.filter(|_| covered(pool));
    let handed: Vec<Instance> = pool
        .instances
        .iter_mut()
        .filter(|inst| only_proven.is_none_or(|p| p.contains(&inst.instance_id)))
        .filter_map(|inst| {
            inst.nonces.pop_front().map(|n| Instance {
                instance_id: inst.instance_id.clone(),
                e2e_pubkey: inst.e2e_pubkey.clone(),
                nonces: VecDeque::from([n]),
            })
        })
        .collect();
    drop(pools);
    if let Ok(mut offered) = state.offered.lock() {
        let entry = offered.entry(chute_id.clone()).or_default();
        entry.retain(|_, (at, _)| at.elapsed() < OFFERED_FOR);
        for inst in &handed {
            entry.insert(
                inst.instance_id.clone(),
                (Instant::now(), inst.e2e_pubkey.clone()),
            );
        }
    }
    // La preuve de ces instances, jointe : le client n'a pas à la demander à part (une requête de
    // moins, et elle couvre exactement les instances reçues). Absente à froid : le client la
    // demande alors à /mycel/attestation.
    let mut reply = serde_json::json!({
        "instances": handed,
        "nonce_expires_in": expires_in,
    });
    if let Some((doc, ids)) = &cached {
        let keys: HashMap<String, String> = handed
            .iter()
            .filter(|i| ids.contains(&i.instance_id))
            .map(|i| (i.instance_id.clone(), i.e2e_pubkey.clone()))
            .collect();
        if !keys.is_empty() {
            let part = evidence_for(&state, &chute_id, doc, &keys).await;
            reply["shared_evidence"] = serde_json::Value::Object(part);
        }
    }
    Ok(Json(reply).into_response())
}

/// Demande à Chutes un stock neuf de nonces pour `chute_id`. `Err(réponse)` : Chutes a refusé
/// (la réponse est relayée telle quelle au client).
async fn fetch_pool(
    state: &AppState,
    chute_id: &str,
) -> Result<Result<NoncePool, reqwest::Response>, ApiError> {
    let resp = state
        .http
        .get(format!("{CHUTES_API}/e2e/instances/{chute_id}"))
        .bearer_auth(&state.cfg.chutes_api_key)
        .send()
        .await?;
    if !resp.status().is_success() {
        return Ok(Err(resp));
    }
    let upstream: UpstreamInstances = resp.json().await.map_err(|_| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "unreadable compute provider response",
        )
    })?;
    let ttl = Duration::from_secs(upstream.nonce_expires_in.unwrap_or(55))
        .saturating_sub(NONCE_SAFETY_MARGIN);
    Ok(Ok(NoncePool {
        instances: upstream.instances,
        expires_at: Instant::now() + ttl,
    }))
}

/// On renouvelle en arrière-plan une preuve partagée qui a cet âge : Chutes met une trentaine
/// de secondes à la produire, et elle est prête avant l'expiration de l'ancienne.
const SHARED_EVIDENCE_REFRESH_AT: Duration = Duration::from_secs(210);
/// Une preuve qui couvre moins d'instances que ça est redemandée après POOR_COVERAGE_RETRY.
const POORLY_COVERED: usize = 3;
const POOR_COVERAGE_RETRY: Duration = Duration::from_secs(60);

/// Tâche de fond : garde prête la preuve partagée des modèles utilisés récemment. Sans elle, le
/// premier message après quelques minutes attendait Chutes une trentaine de secondes.
async fn keep_evidence_warm(state: Shared) {
    loop {
        tokio::time::sleep(Duration::from_secs(10)).await;
        let hot: Vec<String> = match state.hot_pools.lock() {
            Ok(h) => h
                .iter()
                .filter(|(_, at)| at.elapsed() < POOL_HOT_FOR)
                .map(|(id, _)| id.clone())
                .collect(),
            Err(_) => continue,
        };
        for chute_id in hot {
            let due = state
                .shared_evidence
                .lock()
                .await
                .get(&chute_id)
                .is_none_or(|e| {
                    let age = e.fetched_at.elapsed();
                    // Chutes échoue parfois à prouver presque toutes les instances : une preuve qui
                    // en couvre peu est redemandée vite (chaque demande échoue sur d'autres).
                    age >= SHARED_EVIDENCE_REFRESH_AT
                        || (e.instance_ids.len() < POORLY_COVERED && age >= POOR_COVERAGE_RETRY)
                });
            if !due {
                continue;
            }
            // Le verrou n'est pas tenu pendant la demande : les clients lisent l'ancienne preuve.
            if let Ok(fresh) = fetch_shared_evidence(&state, &chute_id).await {
                state.shared_evidence.lock().await.insert(chute_id, fresh);
            }
        }
    }
}

/// Tâche de fond : garde plein le stock de nonces des modèles demandés récemment, pour qu'un
/// message n'attende pas Chutes (1 à 2 s). Ne garde rien sur les utilisateurs : seulement
/// l'heure de la dernière demande par modèle.
async fn keep_pools_warm(state: Shared) {
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let hot: Vec<String> = match state.hot_pools.lock() {
            Ok(mut h) => {
                h.retain(|_, at| at.elapsed() < POOL_HOT_FOR);
                h.keys().cloned().collect()
            }
            Err(_) => continue,
        };
        for chute_id in hot {
            let soon_stale = {
                let pools = state.pools.lock().await;
                pools.get(&chute_id).is_none_or(|p| {
                    Instant::now() + MIN_NONCE_LIFETIME + POOL_REFILL_AHEAD >= p.expires_at
                        || p.instances.iter().all(|i| i.nonces.is_empty())
                })
            };
            if !soon_stale {
                continue;
            }
            // Budget à part pour l'arrière-plan, puis la limite Chutes commune.
            if state.refill_window.lock().await.try_hit().is_err()
                || state.instances_window.lock().await.try_hit().is_err()
            {
                break;
            }
            if let Ok(Ok(pool)) = fetch_pool(&state, &chute_id).await {
                state.pools.lock().await.insert(chute_id, pool);
            }
        }
    }
}

/// Dernier tour drand quicknet. La passerelle ne le vérifie pas : c'est le client qui le fait.
async fn latest_beacon(http: &reqwest::Client) -> Result<Beacon, ApiError> {
    for relay in DRAND_RELAYS {
        let url = format!("{relay}/{DRAND_CHAIN}/public/latest");
        let Ok(resp) = http.get(&url).timeout(Duration::from_secs(5)).send().await else {
            continue;
        };
        let Ok(resp) = resp.error_for_status() else {
            continue;
        };
        if let Ok(b) = resp.json::<Beacon>().await {
            return Ok(b);
        }
    }
    Err(ApiError::new(
        StatusCode::BAD_GATEWAY,
        "drand beacon unreachable",
    ))
}

/// Nonce d'attestation dérivé d'un tour : `hex(SHA256(signature))`, comme côté client.
fn beacon_nonce(b: &Beacon) -> Result<String, ApiError> {
    let sig = hex::decode(&b.signature)
        .map_err(|_| ApiError::new(StatusCode::BAD_GATEWAY, "unreadable drand beacon"))?;
    Ok(hex::encode(Sha256::digest(&sig)))
}

/// Demande une preuve à Chutes avec un nonce drand et la prépare pour tous les clients.
async fn fetch_shared_evidence(
    state: &AppState,
    chute_id: &str,
) -> Result<SharedEvidence, ApiError> {
    let beacon = latest_beacon(&state.http).await?;
    let nonce = beacon_nonce(&beacon)?;
    state
        .evidence_window
        .lock()
        .await
        .try_hit()
        .map_err(ApiError::rate_limited)?;
    let resp = state
        .http
        .get(format!(
            "{CHUTES_API}/chutes/{chute_id}/evidence?nonce={nonce}"
        ))
        .bearer_auth(&state.cfg.chutes_api_key)
        .send()
        .await?;
    if !resp.status().is_success() {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            format!(
                "the compute provider refused the proof ({})",
                resp.status().as_u16()
            ),
        ));
    }
    let mut doc: serde_json::Value = resp.json().await.map_err(|_| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "unreadable compute provider response",
        )
    })?;
    let instance_ids = doc["evidence"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|e| e["instance_id"].as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let obj = doc.as_object_mut().ok_or_else(|| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "unreadable compute provider response",
        )
    })?;
    obj.insert(
        "beacon".into(),
        serde_json::to_value(&beacon).expect("beacon serialization error"),
    );
    enrich_evidence(state, chute_id, &nonce, &mut doc).await;
    Ok(SharedEvidence {
        fetched_at: Instant::now(),
        instance_ids,
        doc: Arc::new(doc),
    })
}

/// Joint à chaque preuve ce que le client irait chercher ailleurs : le collatéral Intel (chez
/// Phala) et l'attestation NVIDIA de ses GPU. Le navigateur n'a plus à contacter Phala ni
/// NVIDIA (ils ne voient plus son IP), et le message part plus vite.
///
/// La passerelle ne peut rien falsifier : le collatéral est signé par Intel (le client le
/// vérifie avec la racine Intel intégrée et refuse un collatéral de plus de 48 h), et les jetons
/// NVIDIA sont signés par NVIDIA et liés au nonce drand et à la clé de l'instance. Ce qui manque
/// ou ne passe pas, le client le refait lui-même.
async fn enrich_evidence(
    state: &AppState,
    chute_id: &str,
    nonce: &str,
    doc: &mut serde_json::Value,
) {
    // Clés E2EE des instances (la liaison NVIDIA en dépend), prises dans le stock de nonces.
    let mut pubkeys = pool_pubkeys(state, chute_id).await;
    if pubkeys.is_empty()
        && state.instances_window.lock().await.try_hit().is_ok()
        && let Ok(Ok(pool)) = fetch_pool(state, chute_id).await
    {
        state.pools.lock().await.insert(chute_id.to_string(), pool);
        pubkeys = pool_pubkeys(state, chute_id).await;
    }
    let Some(list) = doc["evidence"].as_array_mut() else {
        return;
    };
    // Seules les instances du stock de nonces reçoivent des messages : c'est pour elles qu'on
    // fait le travail (une quarantaine d'instances prendrait une quarantaine de secondes).
    let useful = |ev: &serde_json::Value| {
        pubkeys.is_empty()
            || ev["instance_id"]
                .as_str()
                .is_some_and(|id| pubkeys.contains_key(id))
    };
    let jobs = list.iter().filter(|ev| useful(ev)).map(|ev| {
        enrich_entry(
            state,
            nonce,
            ev,
            ev["instance_id"].as_str().and_then(|id| pubkeys.get(id)),
        )
    });
    let results = futures_util::future::join_all(jobs).await;
    for (ev, (collateral, nras)) in list.iter_mut().filter(|ev| useful(ev)).zip(results) {
        if let Some(c) = collateral {
            ev["collateral"] = c;
        }
        if let Some(n) = nras {
            ev["nras"] = n;
        }
    }
}

/// Collatéral Intel et attestation NVIDIA d'une preuve d'instance (`None` pour ce qui n'a pas
/// pu être obtenu : le client le fera lui-même).
async fn enrich_entry(
    state: &AppState,
    nonce: &str,
    ev: &serde_json::Value,
    pubkey: Option<&String>,
) -> (Option<serde_json::Value>, Option<serde_json::Value>) {
    let quote = ev["quote"].as_str().map(String::from);
    let gpu = ev["gpu_evidence"].as_array().cloned().unwrap_or_default();
    let binding = pubkey.map(|pk| hex::encode(Sha256::digest(format!("{nonce}{pk}").as_bytes())));
    let collateral = match quote {
        Some(q) if ev.get("collateral").is_none() => intel_collateral(&q).await,
        _ => None,
    };
    let nras = match binding {
        Some(b) if !gpu.is_empty() && ev.get("nras").is_none() => {
            match nras_attest(&state.http, &gpu, &b).await {
                Some(response) => {
                    let keys = nvidia_keys_for(&state.http, &response).await;
                    Some(serde_json::json!({ "binding": b, "response": response, "keys": keys }))
                }
                None => None,
            }
        }
        _ => None,
    };
    (collateral, nras)
}

async fn pool_pubkeys(state: &AppState, chute_id: &str) -> HashMap<String, String> {
    let mut keys: HashMap<String, String> = state
        .pools
        .lock()
        .await
        .get(chute_id)
        .map(|p| {
            p.instances
                .iter()
                .map(|i| (i.instance_id.clone(), i.e2e_pubkey.clone()))
                .collect()
        })
        .unwrap_or_default();
    keys.extend(offered_pubkeys(state, chute_id));
    keys
}

/// Instances données récemment pour ce chute, avec leur clé E2EE.
fn offered_pubkeys(state: &AppState, chute_id: &str) -> HashMap<String, String> {
    state
        .offered
        .lock()
        .ok()
        .and_then(|o| {
            o.get(chute_id).map(|m| {
                m.iter()
                    .filter(|(_, (at, _))| at.elapsed() < OFFERED_FOR)
                    .map(|(id, (_, pk))| (id.clone(), pk.clone()))
                    .collect()
            })
        })
        .unwrap_or_default()
}

/// Collatéral Intel d'un quote TDX, chez le PCCS de Phala (celui qu'utilise le client).
async fn intel_collateral(quote_b64: &str) -> Option<serde_json::Value> {
    use base64::Engine;
    let quote = base64::engine::general_purpose::STANDARD
        .decode(quote_b64)
        .ok()?;
    let client =
        dcap_qvl::collateral::CollateralClient::with_default_http(dcap_qvl::PHALA_PCCS_URL).ok()?;
    let collateral = tokio::time::timeout(Duration::from_secs(20), client.fetch(&quote))
        .await
        .ok()?
        .ok()?;
    serde_json::to_value(&collateral).ok()
}

/// JWKS de NVIDIA (clé → entrée), gardé 10 minutes : NVIDIA ajoute des clés plusieurs fois par jour.
static NVIDIA_JWKS: Mutex<Option<(Instant, HashMap<String, serde_json::Value>)>> =
    Mutex::const_new(None);
const NVIDIA_JWKS_URL: &str = "https://nras.attestation.nvidia.com/.well-known/jwks.json";

async fn fetch_nvidia_jwks(http: &reqwest::Client) -> Option<HashMap<String, serde_json::Value>> {
    let doc: serde_json::Value = http
        .get(NVIDIA_JWKS_URL)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .ok()?
        .json()
        .await
        .ok()?;
    Some(
        doc["keys"]
            .as_array()?
            .iter()
            .filter_map(|k| Some((k["kid"].as_str()?.to_string(), k.clone())))
            .collect(),
    )
}

/// Clés NVIDIA (kid et chaîne x5c) des jetons d'une réponse NRAS. Le client vérifie chacune
/// jusqu'à un intermédiaire NVIDIA fixé dans son code : la passerelle n'en est que le porteur.
async fn nvidia_keys_for(
    http: &reqwest::Client,
    response: &serde_json::Value,
) -> Vec<serde_json::Value> {
    use base64::Engine;
    let mut tokens: Vec<&str> = response[0][1].as_str().into_iter().collect();
    if let Some(detached) = response[1].as_object() {
        tokens.extend(detached.values().filter_map(|v| v.as_str()));
    }
    let kids: Vec<String> = tokens
        .iter()
        .filter_map(|t| {
            let header = base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(t.split('.').next()?)
                .ok()?;
            let h: serde_json::Value = serde_json::from_slice(&header).ok()?;
            Some(h["kid"].as_str()?.to_string())
        })
        .collect();
    let mut cache = NVIDIA_JWKS.lock().await;
    let stale = cache.as_ref().is_none_or(|(at, keys)| {
        at.elapsed() > Duration::from_secs(600) || kids.iter().any(|k| !keys.contains_key(k))
    });
    if stale && let Some(keys) = fetch_nvidia_jwks(http).await {
        *cache = Some((Instant::now(), keys));
    }
    let Some((_, keys)) = cache.as_ref() else {
        return Vec::new();
    };
    let mut out: Vec<serde_json::Value> =
        kids.iter().filter_map(|k| keys.get(k).cloned()).collect();
    out.dedup_by(|a, b| a["kid"] == b["kid"]);
    out
}

/// Attestation NVIDIA (NRAS) des GPU d'une instance, avec la liaison nonce-clé attendue.
async fn nras_attest(
    http: &reqwest::Client,
    gpu: &[serde_json::Value],
    binding_hex: &str,
) -> Option<serde_json::Value> {
    let arch = gpu.first()?["arch"].as_str()?.to_string();
    let evidence_list: Vec<_> = gpu
        .iter()
        .map(|g| serde_json::json!({ "evidence": g["evidence"], "certificate": g["certificate"] }))
        .collect();
    let body = serde_json::json!({
        "nonce": binding_hex,
        "arch": arch,
        "evidence_list": evidence_list,
        "claims_version": "3.0",
    });
    let resp = http
        .post(NRAS_GPU_URL)
        .json(&body)
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json().await.ok()
}

/// La part de la preuve partagée qui couvre les instances `keys` (identifiant → clé E2EE),
/// complétée du collatéral Intel et de l'attestation NVIDIA quand elle ne les a pas encore (une
/// seule tentative par instance, gardée pour les clients suivants).
async fn evidence_for(
    state: &AppState,
    chute_id: &str,
    doc: &Arc<serde_json::Value>,
    keys: &HashMap<String, String>,
) -> serde_json::Map<String, serde_json::Value> {
    let mut part: Vec<serde_json::Value> = doc["evidence"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter(|ev| {
                    ev["instance_id"]
                        .as_str()
                        .is_some_and(|id| keys.contains_key(id))
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default();

    // Collatéral Intel et attestation NVIDIA pour celles qui n'en ont pas encore (instances
    // données après la construction de la preuve). Une seule tentative par instance.
    let nonce = serde_json::from_value::<Beacon>(doc["beacon"].clone())
        .ok()
        .and_then(|b| beacon_nonce(&b).ok());
    let todo: Vec<usize> = part
        .iter()
        .enumerate()
        .filter(|(_, ev)| {
            ev.get("enrich_tried").is_none()
                && (ev.get("collateral").is_none() || ev.get("nras").is_none())
        })
        .map(|(i, _)| i)
        .collect();
    if let (Some(nonce), false) = (nonce, todo.is_empty()) {
        let results = futures_util::future::join_all(todo.iter().map(|&i| {
            let ev = &part[i];
            enrich_entry(
                state,
                &nonce,
                ev,
                ev["instance_id"].as_str().and_then(|id| keys.get(id)),
            )
        }))
        .await;
        for (&i, (collateral, nras)) in todo.iter().zip(results) {
            if let Some(c) = collateral {
                part[i]["collateral"] = c;
            }
            if let Some(n) = nras {
                part[i]["nras"] = n;
            }
            part[i]["enrich_tried"] = serde_json::Value::Bool(true);
        }
        // Gardé pour les clients suivants (si la preuve n'a pas été renouvelée entre-temps).
        let mut cache = state.shared_evidence.lock().await;
        if let Some(entry) = cache.get_mut(chute_id).filter(|e| Arc::ptr_eq(&e.doc, doc)) {
            let mut updated = (*entry.doc).clone();
            if let Some(list) = updated["evidence"].as_array_mut() {
                for ev in list.iter_mut() {
                    if let Some(done) = todo
                        .iter()
                        .map(|&i| &part[i])
                        .find(|p| p["instance_id"] == ev["instance_id"])
                    {
                        *ev = done.clone();
                    }
                }
            }
            entry.doc = Arc::new(updated);
        }
    }

    let mut out = serde_json::Map::new();
    if let Some(obj) = doc.as_object() {
        for (k, v) in obj {
            if k != "evidence" {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    out.insert("evidence".into(), serde_json::Value::Array(part));
    out
}

/// Preuve partagée : une seule demande à Chutes par modèle toutes les 5 minutes, quel que
/// soit le nombre de clients. Le client vérifie le tour drand, donc sa fraîcheur.
async fn shared_attestation(
    State(state): State<Shared>,
    Path(chute_id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    authorize(&state, &headers)?;
    if !is_uuid(&chute_id) {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "invalid chute_id"));
    }

    // Renouvelée en arrière-plan pour les modèles utilisés (keep_evidence_warm) : ici seulement
    // s'il n'y en a pas, ou plus de valable. Une preuve qui ne couvre pas toutes les instances
    // n'est plus refaite pendant la requête (une quarantaine de secondes d'attente) : on ne donne
    // aux clients que des instances qu'elle couvre (voir e2e_instances).
    let mut cache = state.shared_evidence.lock().await;
    let refresh = cache
        .get(&chute_id)
        .is_none_or(|e| e.fetched_at.elapsed() >= SHARED_EVIDENCE_TTL);
    if refresh {
        match fetch_shared_evidence(&state, &chute_id).await {
            Ok(fresh) => {
                cache.insert(chute_id.clone(), fresh);
            }
            // Échec du renouvellement : on garde une preuve encore valable si on en a une.
            Err(e) => match cache.get(&chute_id) {
                Some(old) if old.fetched_at.elapsed() < SHARED_EVIDENCE_TTL => {}
                _ => return Err(e),
            },
        }
    }
    let doc = cache.get(&chute_id).expect("preuve en cache").doc.clone();
    drop(cache);

    // Seulement les instances que les clients peuvent utiliser : celles données récemment, et le
    // stock de nonces du moment. Quelques dizaines de Ko au lieu de deux Mo.
    let keys = pool_pubkeys(&state, &chute_id).await;
    let out = evidence_for(&state, &chute_id, &doc, &keys).await;
    let body = serde_json::to_vec(&out).expect("JSON sérialisable");
    Ok(([(header::CONTENT_TYPE, "application/json")], body).into_response())
}

fn required_header<'a>(headers: &'a HeaderMap, name: &str) -> Result<&'a str, ApiError> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| ApiError::new(StatusCode::BAD_REQUEST, format!("missing header {name}")))
}

async fn invoke(
    State(state): State<Shared>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let account = authorize(&state, &headers)?;
    let chute_id = required_header(&headers, "x-chute-id")?;
    let instance_id = required_header(&headers, "x-instance-id")?;
    let nonce = required_header(&headers, "x-e2e-nonce")?;
    let stream = required_header(&headers, "x-e2e-stream")?;
    let path = required_header(&headers, "x-e2e-path")?;
    if !is_uuid(chute_id)
        || !is_token(instance_id, 64)
        || !is_e2e_nonce(nonce, 128)
        || !matches!(stream, "true" | "false")
        || !ALLOWED_E2E_PATHS.contains(&path)
    {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid E2EE headers",
        ));
    }
    // Sans streaming, la réponse est un seul bloc chiffré : impossible d'estimer l'usage.
    if stream != "true" {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "streaming is required (X-E2E-Stream: true)",
        ));
    }

    let price = state.prices.get(chute_id).ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "model price unknown, try again in a moment",
        )
    })?;
    let stream_permit = limits_of(&state, &account)?
        .streams
        .clone()
        .try_acquire_owned()
        .map_err(|_| {
            ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "too many answers in progress for this token",
            )
        })?;
    let request_bytes = body.len();
    // Réserve avant d'envoyer : de quoi payer l'entrée et un début de réponse.
    let input_estimate = state.meter.estimate_input(chute_id, request_bytes);
    let held = state
        .ledger
        .hold(
            &account,
            price.revenue(input_estimate, billing::MIN_OUTPUT_TOKENS),
            price.revenue(input_estimate, billing::HOLD_OUTPUT_TOKENS),
        )
        .map_err(|e| match e {
            HoldError::InsufficientBalance => {
                ApiError::new(StatusCode::PAYMENT_REQUIRED, "insufficient balance")
            }
            HoldError::UnknownAccount => ApiError::new(StatusCode::UNAUTHORIZED, "invalid token"),
            HoldError::Internal => {
                ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal state error")
            }
        })?;
    let bill = usage::Bill {
        ledger: state.ledger.clone(),
        account,
        price,
        held,
    };
    let tap = usage::Tap::new(state.meter.clone(), bill, chute_id, request_bytes);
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
        .await;
    let resp = match resp {
        Ok(r) if r.status().is_success() => r,
        // Échec avant toute réponse : Chutes ne facture rien, on ne débite rien.
        other => {
            tap.cancel();
            return match other {
                Ok(r) => passthrough(r).await,
                Err(e) => Err(e.into()),
            };
        }
    };

    // La réponse (chiffrée) est relayée en flux par une tâche à part, qui compte les morceaux
    // au passage. Si le client part, elle lit quand même la réponse jusqu'au bout : Chutes la
    // facture en entier, elle doit donc être comptée en entier. Si le solde s'épuise, elle
    // prévient le client et coupe la réponse.
    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let content_type = resp.headers().get(header::CONTENT_TYPE).cloned();
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(64);
    tokio::spawn(relay_stream(
        resp,
        tap,
        tx,
        stream_permit,
        state.cfg.low_balance,
    ));
    let body = Body::from_stream(futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    }));
    let mut out = Response::new(body);
    *out.status_mut() = status;
    if let Some(ct) = content_type {
        out.headers_mut().insert(header::CONTENT_TYPE, ct);
    }
    Ok(out)
}

/// Événement en clair qui annonce le solde restant à la fin d'une réponse.
fn balance_event(balance: i64, low_threshold: i64) -> Bytes {
    let event = serde_json::json!({"mycel_balance": {
        "balance_usd": billing::nano_to_usd(balance),
        "low": balance < low_threshold,
    }});
    Bytes::from(format!("\n\ndata: {event}\n\n"))
}

/// Relaie la réponse de Chutes vers le client, en la comptant, puis débite le compte et
/// annonce le solde restant.
async fn relay_stream(
    resp: reqwest::Response,
    mut tap: usage::Tap,
    tx: tokio::sync::mpsc::Sender<Result<Bytes, std::io::Error>>,
    _permit: tokio::sync::OwnedSemaphorePermit,
    low_threshold: i64,
) {
    let mut upstream = resp.bytes_stream();
    let mut client_gone = false;
    while let Some(chunk) = upstream.next().await {
        let Ok(bytes) = chunk else {
            if !client_gone {
                let _ = tx
                    .send(Err(std::io::Error::other("flux Chutes interrompu")))
                    .await;
            }
            break;
        };
        tap.feed(&bytes);
        if !client_gone && tx.send(Ok(bytes)).await.is_err() {
            client_gone = true;
        }
        if tap.exhausted() {
            if !client_gone {
                let _ = tx
                    .send(Ok(Bytes::from_static(BALANCE_EXHAUSTED_EVENT.as_bytes())))
                    .await;
            }
            break;
        }
    }
    if let Some(balance) = tap.finish()
        && !client_gone
    {
        let _ = tx.send(Ok(balance_event(balance, low_threshold))).await;
    }
}

// ---------------------------------------------------------------------------
// Démarrage
// ---------------------------------------------------------------------------

/// Accès depuis un navigateur : seulement les origines configurées (l'application web), et
/// seulement les méthodes et en-têtes dont le client a besoin. Pas de cookies.
fn cors(origins: &[HeaderValue]) -> tower_http::cors::CorsLayer {
    use axum::http::{HeaderName, Method};
    tower_http::cors::CorsLayer::new()
        .allow_origin(origins.to_vec())
        .allow_methods([Method::GET, Method::POST])
        .allow_headers([
            header::AUTHORIZATION,
            header::CONTENT_TYPE,
            HeaderName::from_static("x-chute-id"),
            HeaderName::from_static("x-instance-id"),
            HeaderName::from_static("x-e2e-nonce"),
            HeaderName::from_static("x-e2e-stream"),
            HeaderName::from_static("x-e2e-path"),
        ])
        .max_age(Duration::from_secs(3600))
}

const NRAS_GPU_URL: &str = "https://nras.attestation.nvidia.com/v3/attest/gpu";
/// Taille maximale d'une preuve GPU relayée (8 GPU avec certificats : quelques centaines de Ko).
const MAX_NRAS_BODY: usize = 1024 * 1024;

/// Relais NRAS : NVIDIA refuse les appels venant d'un navigateur, et verrait sinon l'IP de chaque
/// utilisateur à chaque vérification (le client ne prend plus chez NVIDIA que ses clés publiques,
/// au plus une fois par heure). La passerelle transmet la preuve et rend la réponse telle
/// quelle. Elle ne peut pas tricher : le client vérifie les jetons de NVIDIA avec les clés
/// publiques qu'il prend lui-même chez NVIDIA. Réservé aux comptes, et seulement pour une preuve
/// GPU (pas un relais ouvert).
async fn nras_gpu(
    State(state): State<Shared>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    authorize(&state, &headers)?;
    if body.len() > MAX_NRAS_BODY {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "GPU evidence too large",
        ));
    }
    let v: serde_json::Value = serde_json::from_slice(&body)
        .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "unreadable GPU evidence"))?;
    let shape_ok = v.as_object().is_some_and(|o| o.len() <= 4)
        && v["nonce"].as_str().is_some_and(|n| n.len() == 64)
        && v["arch"].is_string()
        && v["claims_version"].is_string()
        && v["evidence_list"]
            .as_array()
            .is_some_and(|l| (1..=16).contains(&l.len()));
    if !shape_ok {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "unexpected GPU evidence format",
        ));
    }
    let resp = state
        .http
        .post(NRAS_GPU_URL)
        .json(&v)
        .timeout(Duration::from_secs(60))
        .send()
        .await
        .map_err(|_| {
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                "NVIDIA attestation service unreachable",
            )
        })?;
    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let bytes = resp.bytes().await.map_err(|_| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "NVIDIA attestation response cut off",
        )
    })?;
    Ok((
        status,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        )],
        bytes,
    )
        .into_response())
}

fn app(state: Shared) -> Router {
    let cors = cors(&state.cfg.cors_origins);
    Router::new()
        .route("/health", get(health))
        .route("/v1/models", get(models))
        .route("/mycel/models", get(public_models))
        .route("/mycel/tor/{file}", get(tor_file))
        .route("/e2e/instances/{chute_id}", get(e2e_instances))
        .route("/mycel/attestation/{chute_id}", get(shared_attestation))
        .route("/mycel/usage", get(my_usage))
        .route("/mycel/free", post(claim_free))
        .route("/mycel/keys", get(list_keys).post(create_key))
        .route("/mycel/keys/revoke", post(revoke_key))
        .route("/mycel/account/delete", post(delete_account))
        .route("/mycel/admin/reconciliation", get(admin_reconciliation))
        .route("/mycel/admin/credit", post(admin_credit))
        .route("/mycel/admin/epochs", get(admin_epochs))
        .route("/mycel/admin/treasury", get(admin_treasury))
        .route(
            "/mycel/admin/treasury/convert",
            post(admin_treasury_convert),
        )
        .route("/mycel/admin/treasury/sweep", post(admin_treasury_sweep))
        .route("/mycel/deposit/info", get(deposit_info))
        .route("/mycel/credits/keys", get(credit_keys))
        .route("/mycel/credits/issue", post(credit_issue))
        .route("/mycel/credits/redeem", post(credit_redeem))
        .route("/mycel/deposit/quote", post(deposit_quote))
        .route("/mycel/deposit/quote/{id}", get(deposit_quote_status))
        .route("/mycel/autorefill", get(autorefill_info))
        .route("/mycel/autorefill/link", post(autorefill_link))
        .route("/mycel/autorefill/unlink", post(autorefill_unlink))
        .route("/mycel/autorefill/pull", post(autorefill_pull))
        .route("/mycel/nodes/register", post(node_register))
        .route("/mycel/nodes/bridges", get(node_bridges))
        .route("/mycel/nodes/stats", get(node_stats))
        .route("/mycel/nodes/summary", get(node_summary))
        .route("/mycel/nodes/rewards", get(node_rewards))
        .route("/mycel/nodes/rtc/poll", post(rtc_poll))
        .route("/mycel/nodes/rtc/answer", post(rtc_answer))
        .route("/mycel/nodes/rtc/offer", post(rtc_offer))
        .route("/mycel/nodes/rewards/{week}", get(node_rewards_week))
        .route("/e2e/invoke", post(invoke))
        .route(
            "/mycel/nras/gpu",
            post(nras_gpu).layer(DefaultBodyLimit::max(MAX_NRAS_BODY)),
        )
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(cors)
        .with_state(state)
}

/// Tâche de fond : prix de tous les modèles depuis le catalogue public de Chutes.
async fn refresh_prices(prices: Arc<Prices>, http: reqwest::Client) {
    loop {
        if let Ok(resp) = http
            .get(format!("{CHUTES_LLM}/v1/models"))
            .timeout(Duration::from_secs(30))
            .send()
            .await
            && let Ok(doc) = resp.json::<serde_json::Value>().await
        {
            prices.update_from_models(&doc);
        }
        tokio::time::sleep(PRICES_REFRESH).await;
    }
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

/// Variable d'environnement renseignée : absente ou vide, c'est pareil. `compose.yaml` passe les
/// réglages facultatifs vides (`${VAR:-}`), ce qui ne doit pas être pris pour une valeur fausse.
pub fn env_set(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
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
    if let Err(e) = std::fs::create_dir_all(&cfg.data_dir) {
        eprintln!("dossier de données {} : {e}", cfg.data_dir.display());
        std::process::exit(1);
    }
    let nodes = match nodes::Nodes::open(
        &cfg.data_dir.join("nodes.sqlite"),
        crate::env_set("MYCEL_NODES_ALLOW_PRIVATE").is_some(),
    ) {
        Ok(n) => n,
        Err(e) => {
            eprintln!("base des nœuds : {e}");
            std::process::exit(1);
        }
    };
    let ledger = match Ledger::open(&cfg.data_dir.join("ledger.sqlite")) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("base des soldes : {e}");
            std::process::exit(1);
        }
    };
    // Cagnotte des mineurs : les récompenses des nœuds la lisent dans le registre.
    nodes.set_ledger(ledger.clone());
    // Nœuds de Mycel : servent les utilisateurs, sans part de la cagnotte des mineurs.
    if let Some(wallets) = crate::env_set("MYCEL_REWARD_EXCLUDE") {
        nodes.set_excluded(&wallets);
    }
    // Nœuds en mode WebRTC : mise en relation, et serveur STUN si une adresse est donnée.
    let broker = rtc::Broker::new();
    nodes.set_broker(broker.clone());
    if let Some(addr) = crate::env_set("MYCEL_STUN_ADDR").and_then(|a| a.parse().ok()) {
        tokio::spawn(rtc::stun::serve(addr));
    }
    {
        let broker = broker.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(600)).await;
                broker.prune();
            }
        });
    }
    // Clés des crédits anonymes : créées au premier démarrage (quelques secondes).
    let data_dir = cfg.data_dir.clone();
    let in_use = ledger.credits_in_use();
    let credit_keys =
        match tokio::task::spawn_blocking(move || credits::Keys::load_or_create(&data_dir, in_use))
            .await
        {
            Ok(Ok(k)) => Arc::new(k),
            Ok(Err(e)) => {
                eprintln!("clés des crédits anonymes : {e}");
                std::process::exit(1);
            }
            Err(e) => {
                eprintln!("clés des crédits anonymes : {e}");
                std::process::exit(1);
            }
        };
    for t in &cfg.tokens {
        if let Err(e) = ledger.ensure(&billing::account_id(t)) {
            eprintln!("base des soldes : {e}");
            std::process::exit(1);
        }
    }
    let invoices_cfg = match invoices::Config::load(&http).await {
        Ok(c) => c.map(Arc::new),
        Err(e) => {
            eprintln!("dépôts par adresse : {e}");
            std::process::exit(1);
        }
    };
    if let Some(c) = &invoices_cfg {
        tokio::spawn(invoices::watch(http.clone(), c.clone(), ledger.clone()));
    }
    let treasury = match executor::Config::from_env(&cfg.chutes_api_key) {
        Ok(Some(ex_cfg)) => {
            let ex = Arc::new(executor::Executor {
                cfg: ex_cfg,
                deposits: invoices_cfg.clone(),
                ledger: ledger.clone(),
                http: http.clone(),
                busy: tokio::sync::Mutex::new(()),
            });
            if let Err(e) = ex.check().await {
                eprintln!("exécuteur : {e}");
                std::process::exit(1);
            }
            tokio::spawn(executor::run(ex.clone()));
            Some(ex)
        }
        Ok(None) => None,
        Err(e) => {
            eprintln!("exécuteur : {e}");
            std::process::exit(1);
        }
    };
    let meter = usage::Meter::new();
    let prices = Arc::new(Prices::default());
    tokio::spawn(refresh_prices(prices.clone(), http.clone()));
    tokio::spawn(reconcile::run(
        meter.clone(),
        http.clone(),
        cfg.chutes_api_key.clone(),
    ));
    let state = Arc::new(AppState {
        cfg,
        invoices: invoices_cfg,
        rates: invoices::RateCache::default(),
        swaps: swaps::Config::from_env(),
        treasury,
        credits: credit_keys,
        limits: std::sync::Mutex::new(HashMap::new()),
        newcomers: std::sync::Mutex::new(Window::new(NEWCOMER_REQUESTS_PER_MINUTE)),
        ledger,
        prices,
        http,
        pools: Mutex::new(HashMap::new()),
        hot_pools: std::sync::Mutex::new(HashMap::new()),
        refill_window: Mutex::new(Window::new(POOL_REFILLS_PER_MINUTE)),
        instances_window: Mutex::new(Window::new(INSTANCES_PER_MINUTE)),
        evidence_window: Mutex::new(Window::new(EVIDENCE_PER_MINUTE)),
        models_cache: Mutex::new(None),
        catalog_failed_at: std::sync::Mutex::new(None),
        shared_evidence: Mutex::new(HashMap::new()),
        tordir: Arc::new(tordir::TorDir::default()),
        offered: std::sync::Mutex::new(HashMap::new()),
        meter,
        nodes,
        node_window: Mutex::new(Window::new(NODE_REGISTRATIONS_PER_MINUTE)),
        broker: broker.clone(),
        rtc_window: Mutex::new(Window::new(RTC_OFFERS_PER_MINUTE)),
        stun_url: crate::env_set("MYCEL_STUN_URL"),
    });
    tokio::spawn(nodes::run(state.nodes.clone(), state.tordir.clone()));

    tokio::spawn(keep_pools_warm(state.clone()));
    tokio::spawn(keep_evidence_warm(state.clone()));
    tokio::spawn(tordir::keep_fresh(
        state.tordir.clone(),
        state.http.clone(),
        state.cfg.data_dir.join("tor"),
    ));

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
    fn autorefill_signature_binds_wallet_to_one_account() {
        use alloy::signers::SignerSync;
        let signer = alloy::signers::local::PrivateKeySigner::random();
        let mine = billing::account_id("mon-compte-qui-paie-0123456789abcdef");
        let other = billing::account_id("un-autre-compte-0123456789abcdef0123");
        let sig = signer
            .sign_message_sync(autorefill_message(&mine).as_bytes())
            .unwrap();
        let recovered = |acc: &AccountId| {
            sig.recover_address_from_msg(autorefill_message(acc))
                .unwrap()
        };
        assert_eq!(recovered(&mine), signer.address());
        // La même signature présentée pour un autre compte ne désigne pas ce wallet.
        assert_ne!(recovered(&other), signer.address());
    }

    #[test]
    fn upstream_errors_never_look_like_the_users_balance() {
        // Le compte Chutes de Mycel à sec (402) ne doit pas déclencher la recharge du client.
        assert_eq!(upstream_error(402).0, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(upstream_error(401).0, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(upstream_error(429).0, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(upstream_error(409).0, StatusCode::CONFLICT);
        assert_eq!(upstream_error(500).0, StatusCode::BAD_GATEWAY);
        assert_eq!(upstream_error(503).0, StatusCode::BAD_GATEWAY);
    }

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
    fn e2e_nonce_accepts_chutes_format() {
        // Forme observée : 41 caractères avec des points.
        assert!(is_e2e_nonce("k3J9xQ.vB2mN8pL4.tR7wZ1yH5cF0dG6sA9eU2iO", 128));
        assert!(is_e2e_nonce("abc_DEF-123=", 128));
        assert!(!is_e2e_nonce("abc\r\nX-Evil: 1", 128));
        assert!(!is_e2e_nonce("a/b", 128));
        assert!(!is_e2e_nonce("a b", 128));
        assert!(!is_e2e_nonce("", 128));
        assert!(!is_e2e_nonce(&"a".repeat(129), 128));
        // Les identifiants d'instance gardent la règle stricte.
        assert!(!is_token("a.b", 64));
    }

    #[test]
    fn beacon_nonce_matches_drand_randomness() {
        // Tour réel de quicknet : le relais publie randomness = SHA256(signature).
        let b = Beacon {
            round: 34_325_565,
            signature: "b94538b3bf2e616b05b2a1a755ccb7dda5b7b28a240c903a97985016f8b88c9ac507231982282e5e0bde800f889adc25".into(),
        };
        assert_eq!(
            beacon_nonce(&b).ok().unwrap(),
            "10cdf504ab151be5efb93b33fcd8fc86f8bfd731c0bf3d4165544aaa46fd199f"
        );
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
            expires_at: Instant::now() + Duration::from_secs(40),
        };
        assert!(fresh.usable());
        // Encore valable, mais trop court pour que le client ait le temps de vérifier.
        let short = NoncePool {
            instances: vec![inst.clone()],
            expires_at: Instant::now() + Duration::from_secs(10),
        };
        assert!(!short.usable());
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
