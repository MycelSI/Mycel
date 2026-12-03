//! Soldes, débits et partage du chiffre d'affaires.
//!
//! **Comptes.** Un compte est identifié par `SHA256(jeton d'accès)` : la passerelle ne garde
//! jamais le jeton lui-même. Aujourd'hui, les jetons de test et les crédits passés par l'admin ;
//! demain, les crédits anonymes (signature aveugle) ouvriront des comptes de la même façon.
//!
//! **Unité.** Tous les montants sont en nano-dollars (1 $ = 10⁹), en entiers : aucun arrondi
//! flottant ne s'accumule. Chutes publie ses prix en dollars par million de jetons, soit
//! `prix × 1000` nano-dollars par jeton.
//!
//! **Débit.** Avant d'envoyer une requête, la passerelle réserve une partie du solde. Pendant
//! le flux, si le coût dépasse la réserve, elle l'étend ; si le solde ne suffit plus, le flux
//! est coupé. À la fin, le coût réel est débité et le reste de la réserve est rendu. Le solde
//! ne passe donc pas sous zéro, sauf quand Chutes annonce plus de jetons d'entrée que prévu.
//!
//! **Partage.** Chaque débit est découpé tout de suite : coût Chutes, puis la marge, dont
//! [`MINER_SHARE_BPS`] pour la cagnotte des mineurs et le reste pour Mycel. Seuls les cumuls
//! par jour (tous utilisateurs confondus) sont gardés : ils serviront à financer les rachats du
//! jeton et à calculer les récompenses des relais. Rien n'est gardé par requête.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, RwLock};

use rusqlite::{Connection, params};
use serde::Serialize;
use sha2::{Digest, Sha256};

pub type AccountId = [u8; 32];

/// Nano-dollars par dollar.
pub const NANO: i64 = 1_000_000_000;
/// Part de la marge versée à la cagnotte des mineurs, en points de base (25 %).
pub const MINER_SHARE_BPS: i64 = 2_500;
/// Multiplicateur sur le prix Chutes : ×2 pour les petits modèles, ×1,5 pour les gros.
pub const SMALL_MODEL_MULTIPLIER: f64 = 2.0;
pub const LARGE_MODEL_MULTIPLIER: f64 = 1.5;
/// Un modèle est « gros » si Chutes facture l'entrée au moins à ce prix ($ par million).
pub const LARGE_MODEL_INPUT_USD_PER_M: f64 = 0.80;
/// Réserve initiale et extensions, en jetons de sortie.
pub const HOLD_OUTPUT_TOKENS: u64 = 2048;
pub const EXTEND_OUTPUT_TOKENS: u64 = 1024;
/// Solde minimal pour lancer une requête, en jetons de sortie (en plus de l'entrée).
pub const MIN_OUTPUT_TOKENS: u64 = 256;
/// Durée d'une période de cumul : un jour UTC.
pub const EPOCH_SECS: u64 = 86_400;

pub fn account_id(bearer: &str) -> AccountId {
    Sha256::digest(bearer.as_bytes()).into()
}

pub fn current_epoch() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() / EPOCH_SECS)
        .unwrap_or(0)
}

pub fn nano_to_usd(n: i64) -> f64 {
    n as f64 / NANO as f64
}

// ---------------------------------------------------------------------------
// Prix
// ---------------------------------------------------------------------------

/// Prix de vente d'un modèle, en nano-dollars par jeton (prix Chutes × multiplicateur).
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Price {
    /// Prix Chutes, en nano-dollars par jeton.
    pub chutes_in: f64,
    pub chutes_out: f64,
    pub multiplier: f64,
}

impl Price {
    /// Depuis les prix Chutes, en dollars par million de jetons.
    pub fn from_chutes(input_usd_per_m: f64, output_usd_per_m: f64) -> Option<Self> {
        let ok = |p: f64| p.is_finite() && p >= 0.0;
        if !ok(input_usd_per_m) || !ok(output_usd_per_m) {
            return None;
        }
        let multiplier = if input_usd_per_m >= LARGE_MODEL_INPUT_USD_PER_M {
            LARGE_MODEL_MULTIPLIER
        } else {
            SMALL_MODEL_MULTIPLIER
        };
        Some(Self {
            chutes_in: input_usd_per_m * 1000.0,
            chutes_out: output_usd_per_m * 1000.0,
            multiplier,
        })
    }

    /// Coût Chutes, arrondi au nano-dollar supérieur.
    pub fn chutes_cost(&self, input: u64, output: u64) -> i64 {
        (input as f64 * self.chutes_in + output as f64 * self.chutes_out).ceil() as i64
    }

    /// Prix payé par l'utilisateur, arrondi au nano-dollar supérieur.
    pub fn revenue(&self, input: u64, output: u64) -> i64 {
        ((input as f64 * self.chutes_in + output as f64 * self.chutes_out) * self.multiplier).ceil()
            as i64
    }

    pub fn split(&self, input: u64, output: u64) -> Split {
        let chutes = self.chutes_cost(input, output);
        let revenue = self.revenue(input, output).max(chutes);
        let margin = revenue - chutes;
        let miners = margin * MINER_SHARE_BPS / 10_000;
        Split {
            revenue,
            chutes,
            mycel: margin - miners,
            miners,
        }
    }
}

/// Découpage d'un débit. `revenue = chutes + mycel + miners`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Split {
    pub revenue: i64,
    pub chutes: i64,
    pub mycel: i64,
    pub miners: i64,
}

/// Prix courants par `chute_id`, rafraîchis depuis le catalogue public de Chutes.
#[derive(Default)]
pub struct Prices(RwLock<HashMap<String, Price>>);

impl Prices {
    pub fn get(&self, chute_id: &str) -> Option<Price> {
        self.0.read().ok()?.get(chute_id).copied()
    }

    pub fn snapshot(&self) -> HashMap<String, Price> {
        self.0.read().map(|p| p.clone()).unwrap_or_default()
    }

    /// Remplace les prix d'après la réponse de `GET /v1/models`. Renvoie le nombre de modèles.
    pub fn update_from_models(&self, doc: &serde_json::Value) -> usize {
        let mut fresh = HashMap::new();
        for m in doc["data"].as_array().into_iter().flatten() {
            let (Some(id), Some(i), Some(o)) = (
                m["chute_id"].as_str(),
                m["pricing"]["prompt"].as_f64(),
                m["pricing"]["completion"].as_f64(),
            ) else {
                continue;
            };
            if let Some(p) = Price::from_chutes(i, o) {
                fresh.insert(id.to_string(), p);
            }
        }
        let n = fresh.len();
        // Une réponse vide ne doit pas effacer des prix connus.
        if n > 0
            && let Ok(mut p) = self.0.write()
        {
            *p = fresh;
        }
        n
    }
}

// ---------------------------------------------------------------------------
// Grand livre
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
pub enum HoldError {
    UnknownAccount,
    InsufficientBalance,
    Internal,
}

#[derive(Clone, Copy, Default)]
struct Account {
    balance: i64,
    /// Montant réservé par les flux en cours (en mémoire seulement).
    held: i64,
}

/// Cumuls d'une période, tous utilisateurs confondus.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Epoch {
    pub epoch: u64,
    pub requests: u64,
    pub revenue: i64,
    pub chutes: i64,
    pub mycel: i64,
    pub miners: i64,
}

/// Dépôt par adresse unique encore relié à son compte : pas encore payé, ou crédité et dans son
/// délai de grâce (un complément envoyé à la même adresse est encore crédité).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingInvoice {
    pub id: [u8; 16],
    pub salt: [u8; 32],
    pub send_units: u128,
    pub credit: i64,
    pub expires_at: u64,
    /// Déjà crédité sur ce dépôt, en nano-dollars (0 s'il n'a pas encore été payé).
    pub credited: i64,
    /// Crédité au moins une fois (statut 2).
    pub paid: bool,
}

/// États d'un dépôt dans la base.
const INVOICE_OPEN: i64 = 0;
/// Prêt à balayer, lien avec le compte effacé.
const INVOICE_SWEEPABLE: i64 = 1;
/// Crédité, encore relié au compte pendant le délai de grâce, pas encore balayé.
const INVOICE_GRACE: i64 = 2;

/// État d'un dépôt, vu par le client.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum InvoiceStatus {
    Pending,
    Credited,
}

/// Part des frais de conversion d'un devis qui revient à un crédit passé de `before` à `after`
/// (au prorata du crédit du devis, sans dépasser les frais prévus).
fn conversion_fee_share(conv_fee: i64, before: i64, after: i64, quoted: i64) -> i64 {
    if quoted <= 0 || conv_fee <= 0 {
        return 0;
    }
    let part =
        |c: i64| (i128::from(c.min(quoted)) * i128::from(conv_fee) / i128::from(quoted)) as i64;
    part(after) - part(before)
}

/// Devis encore valables en même temps, par compte.
pub const MAX_OPEN_QUOTES_PER_ACCOUNT: i64 = 3;
/// Dépôts surveillés en même temps, tous comptes confondus.
pub const MAX_OPEN_INVOICES: i64 = 5_000;
/// Devis encore valables de comptes pas encore créés (nouveaux utilisateurs), en tout.
pub const MAX_OPEN_NEWCOMER_INVOICES: i64 = 500;
/// Devis expirés encore surveillés (paiements en retard), tous comptes confondus.
pub const MAX_EXPIRED_WATCHED: i64 = 20_000;

/// Compteur : part Chutes des dépôts et de l'usage, pas encore convertie en TAO.
pub const TO_CONVERT: &str = "to_convert";
/// Essai gratuit : le solde d'un compte est complété jusqu'à ce montant (0,003 $, de quoi faire
/// 3 à 7 réponses selon le modèle)…
pub const FREE_GRANT: i64 = 3_000_000;
/// …au plus une fois par ce délai…
pub const FREE_EVERY_SECS: u64 = 48 * 3600;
/// …et jamais plus que ce total par jour, tous comptes confondus (les comptes sont gratuits à
/// créer : ce plafond borne ce qu'un abus peut coûter).
pub const FREE_DAILY_CAP: i64 = 3 * NANO;
/// Clés d'API au plus par compte.
pub const MAX_API_KEYS: i64 = 50;

#[derive(Debug, PartialEq, Eq)]
pub enum FreeError {
    /// Déjà servi : prochain essai possible à cette date (secondes Unix).
    NotYet(u64),
    /// Le budget gratuit du jour est épuisé.
    Exhausted,
    /// Le compte a déjà au moins le montant gratuit.
    NotNeeded,
    Internal,
}

/// Compteur : crédits anonymes retirés et pas encore déposés (dus aux utilisateurs).
pub const CREDITS_OUTSTANDING: &str = "credits_outstanding";
/// Durée pendant laquelle un retrait de crédits peut être rejoué (réponse perdue).
pub const ISSUE_REPLAY_SECS: u64 = 24 * 3600;

#[derive(Debug, PartialEq, Eq)]
pub enum IssueError {
    UnknownAccount,
    InsufficientBalance,
    /// Identifiant de retrait déjà utilisé par un autre compte, ou montant nul.
    Invalid,
    Signing(String),
    Internal,
}

#[derive(Debug, PartialEq, Eq)]
pub enum RedeemError {
    /// Le jeton à cette position a déjà été dépensé.
    AlreadySpent(usize),
    Internal,
}

/// Compteur : TAO arrivé (en gwei) pas encore rapproché d'une conversion en cours.
pub const TAO_ARRIVED: &str = "tao_arrived_gwei";

/// Soldes (SQLite, écrits à chaque débit) et réserves (en mémoire).
pub struct Ledger {
    db: Mutex<Connection>,
    accounts: Mutex<HashMap<AccountId, Account>>,
    /// Empreinte d'une clé d'API → compte.
    keys: Mutex<HashMap<AccountId, AccountId>>,
}

impl Ledger {
    pub fn open(path: &Path) -> rusqlite::Result<Arc<Self>> {
        Self::with_connection(Connection::open(path)?)
    }

    #[cfg(test)]
    pub fn in_memory() -> Arc<Self> {
        Self::with_connection(Connection::open_in_memory().expect("SQLite")).expect("schéma")
    }

    fn with_connection(conn: Connection) -> rusqlite::Result<Arc<Self>> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = FULL;
             CREATE TABLE IF NOT EXISTS accounts (
                 id      BLOB PRIMARY KEY,
                 balance INTEGER NOT NULL
             );
             -- Ancien système de dépôt signé (retiré le 30 nov. 2026) ; table gardée, sans usage.
             CREATE TABLE IF NOT EXISTS deposits (
                 id BLOB PRIMARY KEY
             );
             -- Dépôts par adresse unique. `account` est effacé dès le crédit ; la ligne ne sert
             -- ensuite qu'à balayer l'adresse vers le collecteur.
             CREATE TABLE IF NOT EXISTS invoices (
                 id         BLOB PRIMARY KEY,
                 salt       BLOB NOT NULL,
                 method     TEXT NOT NULL,
                 account    BLOB,
                 send_units TEXT NOT NULL,
                 credit     INTEGER NOT NULL,
                 expires_at INTEGER NOT NULL,
                 status     INTEGER NOT NULL DEFAULT 0
             );
             CREATE TABLE IF NOT EXISTS counters (
                 name  TEXT PRIMARY KEY,
                 value INTEGER NOT NULL
             );
             -- Historique des opérations de trésorerie (aucune donnée d'utilisateur).
             CREATE TABLE IF NOT EXISTS treasury_log (
                 at      INTEGER NOT NULL,
                 kind    TEXT NOT NULL,
                 chain   TEXT NOT NULL,
                 amount  TEXT NOT NULL,
                 tx      TEXT,
                 note    TEXT
             );
             -- Crédits anonymes : empreintes des jetons dépensés (jamais le jeton lui-même), et
             -- réponses des retraits récents (pour rejouer une réponse perdue).
             CREATE TABLE IF NOT EXISTS credit_spent (
                 id BLOB PRIMARY KEY
             ) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS credit_issues (
                 request_id BLOB PRIMARY KEY,
                 account    BLOB NOT NULL,
                 response   TEXT NOT NULL,
                 at         INTEGER NOT NULL
             );
             -- Clés d'API : plusieurs clés pour un même compte (même solde). Seule l'empreinte de
             -- chaque clé est gardée, comme pour les comptes.
             CREATE TABLE IF NOT EXISTS api_keys (
                 key_hash   BLOB PRIMARY KEY,
                 account    BLOB NOT NULL,
                 label      TEXT NOT NULL,
                 created_at INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS api_keys_by_account ON api_keys (account);
             -- Essai gratuit : date du dernier coup de pouce par compte.
             CREATE TABLE IF NOT EXISTS free_grants (
                 account BLOB PRIMARY KEY,
                 last_at INTEGER NOT NULL
             );
             -- Conversions en TAO envoyées mais pas encore livrées (TAO Intents, ChangeNOW).
             CREATE TABLE IF NOT EXISTS conversions (
                 id           INTEGER PRIMARY KEY AUTOINCREMENT,
                 route        TEXT NOT NULL,
                 amount       INTEGER NOT NULL,
                 expected_gwei INTEGER NOT NULL,
                 opened_at    INTEGER NOT NULL
             );
             -- Recharge automatique (facultative) : wallet relié à un compte qui paie, par une
             -- signature du wallet. C'est le seul endroit où Mycel connaît une adresse de wallet.
             CREATE TABLE IF NOT EXISTS autorefill (
                 wallet    BLOB PRIMARY KEY,
                 account   BLOB NOT NULL,
                 linked_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS epochs (
                 epoch    INTEGER PRIMARY KEY,
                 requests INTEGER NOT NULL,
                 revenue  INTEGER NOT NULL,
                 chutes   INTEGER NOT NULL,
                 mycel    INTEGER NOT NULL,
                 miners   INTEGER NOT NULL
             );",
        )?;
        // Ajout du 29 nov. 2026 : montant déjà crédité par dépôt (compléments, paiements en
        // plusieurs fois). Sans effet si la colonne existe déjà.
        let has_credited: bool = conn
            .prepare("SELECT 1 FROM pragma_table_info('invoices') WHERE name = 'credited'")?
            .exists([])?;
        if !has_credited {
            conn.execute_batch(
                "ALTER TABLE invoices ADD COLUMN credited INTEGER NOT NULL DEFAULT 0;",
            )?;
        }
        // Frais de conversion payés par le client en plus du crédit : ils restent sur le
        // portefeuille chaud pour payer la conversion, au lieu de partir dans la marge.
        let has_conv_fee: bool = conn
            .prepare("SELECT 1 FROM pragma_table_info('invoices') WHERE name = 'conv_fee'")?
            .exists([])?;
        if !has_conv_fee {
            conn.execute_batch(
                "ALTER TABLE invoices ADD COLUMN conv_fee INTEGER NOT NULL DEFAULT 0;",
            )?;
        }
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS invoices_by_status ON invoices (method, status);
             CREATE INDEX IF NOT EXISTS invoices_by_account ON invoices (account, status);",
        )?;
        let mut accounts = HashMap::new();
        {
            let mut stmt = conn.prepare("SELECT id, balance FROM accounts")?;
            let rows =
                stmt.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?)))?;
            for row in rows {
                let (id, balance) = row?;
                if let Ok(id) = AccountId::try_from(id.as_slice()) {
                    accounts.insert(id, Account { balance, held: 0 });
                }
            }
        }
        let mut keys = HashMap::new();
        {
            let mut stmt = conn.prepare("SELECT key_hash, account FROM api_keys")?;
            let rows = stmt.query_map([], |r| {
                Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?))
            })?;
            for row in rows {
                let (k, a) = row?;
                if let (Ok(k), Ok(a)) = (
                    AccountId::try_from(k.as_slice()),
                    AccountId::try_from(a.as_slice()),
                ) {
                    keys.insert(k, a);
                }
            }
        }
        Ok(Arc::new(Self {
            db: Mutex::new(conn),
            accounts: Mutex::new(accounts),
            keys: Mutex::new(keys),
        }))
    }

    pub fn exists(&self, id: &AccountId) -> bool {
        self.accounts.lock().is_ok_and(|a| a.contains_key(id))
    }

    /// (solde, disponible) en nano-dollars.
    pub fn balance(&self, id: &AccountId) -> Option<(i64, i64)> {
        let a = *self.accounts.lock().ok()?.get(id)?;
        Some((a.balance, a.balance - a.held))
    }

    /// Compte désigné par l'empreinte d'un jeton : le compte lui-même, ou celui d'une clé d'API.
    pub fn resolve(&self, token_hash: &AccountId) -> Option<AccountId> {
        if self.exists(token_hash) {
            return Some(*token_hash);
        }
        self.keys.lock().ok()?.get(token_hash).copied()
    }

    /// Nouvelle clé d'API pour `account` (on ne garde que son empreinte). Faux si le compte a déjà
    /// [`MAX_API_KEYS`] clés.
    pub fn create_api_key(
        &self,
        account: &AccountId,
        key_hash: &AccountId,
        label: &str,
        now: u64,
    ) -> rusqlite::Result<bool> {
        let mut keys = self.keys.lock().map_err(|_| poisoned())?;
        let db = self.db.lock().map_err(|_| poisoned())?;
        let n: i64 = db.query_row(
            "SELECT COUNT(*) FROM api_keys WHERE account = ?1",
            params![account.as_slice()],
            |r| r.get(0),
        )?;
        if n >= MAX_API_KEYS {
            return Ok(false);
        }
        db.execute(
            "INSERT INTO api_keys (key_hash, account, label, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![key_hash.as_slice(), account.as_slice(), label, now as i64],
        )?;
        keys.insert(*key_hash, *account);
        Ok(true)
    }

    /// Recharge automatique : relie un wallet (prouvé par sa signature) à un compte. Un wallet
    /// n'est relié qu'à un seul compte : le dernier qui l'a prouvé.
    pub fn link_autorefill(&self, wallet: &[u8; 20], account: &AccountId) -> rusqlite::Result<()> {
        let db = self.db.lock().map_err(|_| poisoned())?;
        db.execute(
            "INSERT INTO autorefill (wallet, account, linked_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(wallet) DO UPDATE SET account = excluded.account,
                                               linked_at = excluded.linked_at",
            params![
                wallet.as_slice(),
                account.as_slice(),
                crate::invoices::unix_now() as i64
            ],
        )?;
        Ok(())
    }

    /// Le compte auquel ce wallet est relié pour la recharge automatique.
    pub fn autorefill_account(&self, wallet: &[u8; 20]) -> Option<AccountId> {
        let db = self.db.lock().ok()?;
        let v: Vec<u8> = db
            .query_row(
                "SELECT account FROM autorefill WHERE wallet = ?1",
                params![wallet.as_slice()],
                |r| r.get(0),
            )
            .ok()?;
        v.try_into().ok()
    }

    /// Retire le lien d'un wallet, s'il appartient à ce compte. Vrai si un lien a été retiré.
    pub fn unlink_autorefill(&self, wallet: &[u8; 20], account: &AccountId) -> bool {
        let Ok(db) = self.db.lock() else {
            return false;
        };
        db.execute(
            "DELETE FROM autorefill WHERE wallet = ?1 AND account = ?2",
            params![wallet.as_slice(), account.as_slice()],
        )
        .is_ok_and(|n| n > 0)
    }

    /// Clés d'un compte : (identifiant court, nom, date de création). Ni la clé, ni son usage.
    pub fn list_api_keys(&self, account: &AccountId) -> Vec<(String, String, u64)> {
        let Ok(db) = self.db.lock() else {
            return Vec::new();
        };
        let Ok(mut stmt) = db.prepare(
            "SELECT key_hash, label, created_at FROM api_keys WHERE account = ?1 ORDER BY created_at",
        ) else {
            return Vec::new();
        };
        stmt.query_map(params![account.as_slice()], |r| {
            Ok((
                r.get::<_, Vec<u8>>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .map(|rows| {
            rows.filter_map(Result::ok)
                .map(|(h, l, at)| (hex::encode(&h[..8]), l, at as u64))
                .collect()
        })
        .unwrap_or_default()
    }

    /// Révoque la clé d'identifiant court `id` (16 caractères hex) du compte. Vrai si trouvée.
    pub fn revoke_api_key(&self, account: &AccountId, id: &str) -> rusqlite::Result<bool> {
        let mut keys = self.keys.lock().map_err(|_| poisoned())?;
        let found: Option<AccountId> = keys
            .iter()
            .find(|(k, a)| *a == account && hex::encode(&k[..8]) == id)
            .map(|(k, _)| *k);
        let Some(k) = found else {
            return Ok(false);
        };
        self.db.lock().map_err(|_| poisoned())?.execute(
            "DELETE FROM api_keys WHERE key_hash = ?1",
            params![k.as_slice()],
        )?;
        keys.remove(&k);
        Ok(true)
    }

    /// Essai gratuit : complète le solde jusqu'à [`FREE_GRANT`], au plus une fois par
    /// [`FREE_EVERY_SECS`], dans la limite de [`FREE_DAILY_CAP`] par jour pour tout le monde.
    /// Crée le compte au besoin. Renvoie le montant ajouté.
    pub fn claim_free(&self, id: &AccountId, now: u64) -> Result<i64, FreeError> {
        let mut accounts = self.accounts.lock().map_err(|_| FreeError::Internal)?;
        let current = accounts.get(id).map_or(0, |a| a.balance);
        if current >= FREE_GRANT {
            return Err(FreeError::NotNeeded);
        }
        // Un compte en négatif (dernier morceau au-delà de l'estimation) reçoit l'essai, pas
        // l'effacement de sa dette : sinon un seul compte vidait le budget quotidien commun.
        let grant = FREE_GRANT - current.max(0);
        let mut db = self.db.lock().map_err(|_| FreeError::Internal)?;
        let tx = db.transaction().map_err(|_| FreeError::Internal)?;
        let last: Option<i64> = tx
            .query_row(
                "SELECT last_at FROM free_grants WHERE account = ?1",
                params![id.as_slice()],
                |r| r.get(0),
            )
            .ok();
        if let Some(last) = last {
            let next = last as u64 + FREE_EVERY_SECS;
            if now < next {
                return Err(FreeError::NotYet(next));
            }
        }
        let day_key = format!("free:{}", now / 86_400);
        let today: i64 = tx
            .query_row(
                "SELECT value FROM counters WHERE name = ?1",
                params![day_key],
                |r| r.get(0),
            )
            .unwrap_or(0);
        if today + grant > FREE_DAILY_CAP {
            return Err(FreeError::Exhausted);
        }
        let balance = current.max(0) + grant;
        (|| -> rusqlite::Result<()> {
            tx.execute(
                "INSERT INTO accounts (id, balance) VALUES (?1, ?2)
                 ON CONFLICT(id) DO UPDATE SET balance = excluded.balance",
                params![id.as_slice(), balance],
            )?;
            tx.execute(
                "INSERT INTO free_grants (account, last_at) VALUES (?1, ?2)
                 ON CONFLICT(account) DO UPDATE SET last_at = excluded.last_at",
                params![id.as_slice(), now as i64],
            )?;
            tx.execute(
                "INSERT INTO counters (name, value) VALUES (?1, ?2)
                 ON CONFLICT(name) DO UPDATE SET value = value + excluded.value",
                params![day_key, grant],
            )?;
            // Comme pour un dépôt : la moitié est à convertir pour payer Chutes (sinon le coût
            // des réponses gratuites partait en marge et le solde Chutes baissait sans rien
            // de prévu pour le remplir).
            tx.execute(
                "INSERT INTO counters (name, value) VALUES (?1, ?2)
                 ON CONFLICT(name) DO UPDATE SET value = value + excluded.value",
                params![TO_CONVERT, grant / 2],
            )?;
            // Les vieux compteurs du jour ne servent plus.
            tx.execute(
                "DELETE FROM counters WHERE name LIKE 'free:%' AND name < ?1",
                params![format!("free:{}", now / 86_400 - 7)],
            )?;
            Ok(())
        })()
        .map_err(|_| FreeError::Internal)?;
        tx.commit().map_err(|_| FreeError::Internal)?;
        accounts.entry(*id).or_default().balance = balance;
        Ok(grant)
    }

    /// Prochain essai gratuit possible pour ce compte (secondes Unix ; 0 : tout de suite).
    pub fn free_next_at(&self, id: &AccountId) -> u64 {
        self.db
            .lock()
            .ok()
            .and_then(|db| {
                db.query_row(
                    "SELECT last_at FROM free_grants WHERE account = ?1",
                    params![id.as_slice()],
                    |r| r.get::<_, i64>(0),
                )
                .ok()
            })
            .map_or(0, |last| last as u64 + FREE_EVERY_SECS)
    }

    /// Supprime un compte, ses clés d'API et son essai gratuit. Refusé pendant une réponse en
    /// cours. Renvoie le solde abandonné.
    pub fn delete_account(&self, id: &AccountId) -> Result<i64, HoldError> {
        let mut accounts = self.accounts.lock().map_err(|_| HoldError::Internal)?;
        let mut keys = self.keys.lock().map_err(|_| HoldError::Internal)?;
        let acc = accounts.get(id).copied().ok_or(HoldError::UnknownAccount)?;
        if acc.held > 0 {
            return Err(HoldError::InsufficientBalance);
        }
        let mut db = self.db.lock().map_err(|_| HoldError::Internal)?;
        let tx = db.transaction().map_err(|_| HoldError::Internal)?;
        (|| -> rusqlite::Result<()> {
            tx.execute("DELETE FROM accounts WHERE id = ?1", params![id.as_slice()])?;
            tx.execute(
                "DELETE FROM api_keys WHERE account = ?1",
                params![id.as_slice()],
            )?;
            tx.execute(
                "DELETE FROM free_grants WHERE account = ?1",
                params![id.as_slice()],
            )?;
            tx.execute(
                "DELETE FROM autorefill WHERE account = ?1",
                params![id.as_slice()],
            )?;
            Ok(())
        })()
        .map_err(|_| HoldError::Internal)?;
        tx.commit().map_err(|_| HoldError::Internal)?;
        accounts.remove(id);
        keys.retain(|_, a| a != id);
        Ok(acc.balance.max(0))
    }

    /// Ouvre un compte à zéro s'il n'existe pas.
    pub fn ensure(&self, id: &AccountId) -> rusqlite::Result<()> {
        let mut accounts = self.accounts.lock().map_err(|_| poisoned())?;
        if accounts.contains_key(id) {
            return Ok(());
        }
        self.db.lock().map_err(|_| poisoned())?.execute(
            "INSERT OR IGNORE INTO accounts (id, balance) VALUES (?1, 0)",
            params![id.as_slice()],
        )?;
        accounts.insert(*id, Account::default());
        Ok(())
    }

    /// Crédite un compte (en le créant au besoin). Renvoie le nouveau solde.
    pub fn credit(&self, id: &AccountId, amount: i64) -> rusqlite::Result<i64> {
        let mut accounts = self.accounts.lock().map_err(|_| poisoned())?;
        let acc = accounts.entry(*id).or_default();
        let balance = acc.balance.saturating_add(amount);
        self.db.lock().map_err(|_| poisoned())?.execute(
            "INSERT INTO accounts (id, balance) VALUES (?1, ?2)
             ON CONFLICT(id) DO UPDATE SET balance = excluded.balance",
            params![id.as_slice(), balance],
        )?;
        acc.balance = balance;
        Ok(balance)
    }

    /// Réserve `want` (au plus le disponible), à condition qu'au moins `min` soit disponible.
    pub fn hold(&self, id: &AccountId, min: i64, want: i64) -> Result<i64, HoldError> {
        let mut accounts = self.accounts.lock().map_err(|_| HoldError::Internal)?;
        let acc = accounts.get_mut(id).ok_or(HoldError::UnknownAccount)?;
        let available = acc.balance - acc.held;
        if available < min.max(1) {
            return Err(HoldError::InsufficientBalance);
        }
        let held = want.clamp(min.max(1), available);
        acc.held += held;
        Ok(held)
    }

    /// Étend une réserve d'au plus `want`. Renvoie le montant ajouté (0 si le solde est épuisé).
    pub fn extend(&self, id: &AccountId, want: i64) -> i64 {
        let Ok(mut accounts) = self.accounts.lock() else {
            return 0;
        };
        let Some(acc) = accounts.get_mut(id) else {
            return 0;
        };
        let add = want.clamp(0, (acc.balance - acc.held).max(0));
        acc.held += add;
        add
    }

    /// Enregistre un devis de dépôt.
    #[allow(clippy::too_many_arguments)]
    pub fn create_invoice(
        &self,
        id: &[u8; 16],
        salt: &[u8; 32],
        method: &str,
        account: &AccountId,
        send_units: u128,
        credit: i64,
        conv_fee: i64,
        expires_at: u64,
    ) -> rusqlite::Result<bool> {
        let mut db = self.db.lock().map_err(|_| poisoned())?;
        let tx = db.transaction()?;
        // Limites contre l'inondation de devis (chaque devis ouvert est surveillé sur la
        // blockchain) : quelques devis encore valables par compte, et un plafond global.
        let now = crate::invoices::unix_now() as i64;
        let mine: i64 = tx.query_row(
            "SELECT COUNT(*) FROM invoices WHERE account = ?1 AND status = 0 AND expires_at >= ?2",
            params![account.as_slice(), now],
            |r| r.get(0),
        )?;
        // Le plafond global ne compte que les devis encore valables et les dépôts en délai de
        // grâce : des devis expirés jamais payés ne doivent pas bloquer tout le monde.
        let open: i64 = tx.query_row(
            "SELECT COUNT(*) FROM invoices
             WHERE (status = 0 AND expires_at >= ?1) OR status = 2",
            params![now],
            |r| r.get(0),
        )?;
        if mine >= MAX_OPEN_QUOTES_PER_ACCOUNT || open >= MAX_OPEN_INVOICES {
            return Ok(false);
        }
        // Une adresse de dépôt (sel + moyen) n'est surveillée que par un seul devis à la fois :
        // deux devis sur la même adresse verraient le même versement et le crédit serait
        // doublé (recharge automatique dont le sel n'a pas pu être relu après un échec).
        let same_address: bool = tx
            .prepare(
                "SELECT 1 FROM invoices WHERE salt = ?1 AND method = ?2
                 AND ((status = 0 AND expires_at >= ?3) OR status = 2)",
            )?
            .exists(params![salt.as_slice(), method, now])?;
        if same_address {
            return Ok(false);
        }
        // Un compte pas encore créé ne coûte rien à inventer : ces devis ont leur propre
        // plafond, pour qu'une inondation ne bloque pas les dépôts des comptes existants.
        let known: bool = tx
            .prepare("SELECT 1 FROM accounts WHERE id = ?1")?
            .exists(params![account.as_slice()])?;
        if !known {
            let newcomers: i64 = tx.query_row(
                "SELECT COUNT(*) FROM invoices i
                 WHERE i.status = 0 AND i.expires_at >= ?1
                   AND NOT EXISTS (SELECT 1 FROM accounts a WHERE a.id = i.account)",
                params![now],
                |r| r.get(0),
            )?;
            if newcomers >= MAX_OPEN_NEWCOMER_INVOICES {
                return Ok(false);
            }
        }
        // Les devis expirés restent surveillés (lentement) pour créditer un paiement en retard.
        // Au-delà de MAX_EXPIRED_WATCHED, les plus anciens qui n'ont rien reçu sont oubliés plus
        // tôt que prévu : la surveillance reste bornée même sous une inondation de devis.
        let expired: i64 = tx.query_row(
            "SELECT COUNT(*) FROM invoices WHERE status = 0 AND expires_at < ?1",
            params![now],
            |r| r.get(0),
        )?;
        if expired >= MAX_EXPIRED_WATCHED {
            tx.execute(
                "DELETE FROM invoices WHERE rowid IN (
                     SELECT rowid FROM invoices
                     WHERE status = 0 AND expires_at < ?1 AND credited = 0
                     ORDER BY expires_at LIMIT ?2)",
                params![now, expired - MAX_EXPIRED_WATCHED + 1],
            )?;
        }
        tx.execute(
            "INSERT INTO invoices (id, salt, method, account, send_units, credit, expires_at,
                                   conv_fee)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                id.as_slice(),
                salt.as_slice(),
                method,
                account.as_slice(),
                send_units.to_string(),
                credit,
                expires_at as i64,
                conv_fee
            ],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Dépôts encore reliés à leur compte pour un moyen donné : en attente de paiement, ou
    /// crédités et dans leur délai de grâce.
    pub fn pending_invoices(&self, method: &str) -> Vec<PendingInvoice> {
        let Ok(db) = self.db.lock() else {
            return Vec::new();
        };
        let Ok(mut stmt) = db.prepare(
            "SELECT id, salt, send_units, credit, expires_at, credited, status FROM invoices
             WHERE method = ?1 AND status IN (0, 2)",
        ) else {
            return Vec::new();
        };
        stmt.query_map(params![method], |r| {
            Ok((
                r.get::<_, Vec<u8>>(0)?,
                r.get::<_, Vec<u8>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, i64>(6)?,
            ))
        })
        .map(|rows| {
            rows.filter_map(Result::ok)
                .filter_map(|(id, salt, send, credit, exp, credited, status)| {
                    Some(PendingInvoice {
                        id: id.try_into().ok()?,
                        salt: salt.try_into().ok()?,
                        send_units: send.parse().ok()?,
                        credit,
                        expires_at: exp as u64,
                        credited,
                        paid: status == INVOICE_GRACE,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
    }

    /// Porte le crédit total d'un dépôt à `total` : seul l'écart avec ce qui a déjà été crédité
    /// est ajouté au compte (paiement en plusieurs fois, complément envoyé à la même adresse).
    /// Le dépôt reste relié à son compte jusqu'à [`Self::unlink_invoice`]. S'ajoutent au montant
    /// à convertir pour Chutes : la moitié de l'écart (la part Chutes minimale ; le complément
    /// suit l'usage réel, voir [`Self::settle`]) et la part correspondante des frais de
    /// conversion payés par le client, pour que la conversion ne soit pas prise sur la part
    /// Chutes. Renvoie le nouveau solde, ou `None` si rien n'a
    /// changé (déjà crédité de ce montant, ou dépôt plus relié à un compte).
    pub fn credit_invoice(&self, id: &[u8; 16], total: i64) -> rusqlite::Result<Option<i64>> {
        let mut accounts = self.accounts.lock().map_err(|_| poisoned())?;
        let mut db = self.db.lock().map_err(|_| poisoned())?;
        let tx = db.transaction()?;
        let row: Option<(Option<Vec<u8>>, i64, i64, i64)> = tx
            .query_row(
                "SELECT account, credited, credit, conv_fee FROM invoices
                 WHERE id = ?1 AND status IN (0, 2)",
                params![id.as_slice()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .ok();
        let Some((Some(account), credited, quoted, conv_fee)) = row else {
            return Ok(None);
        };
        let Ok(account) = AccountId::try_from(account.as_slice()) else {
            return Ok(None);
        };
        let delta = total - credited;
        if delta <= 0 {
            return Ok(None);
        }
        let to_convert = delta / 2 + conversion_fee_share(conv_fee, credited, total, quoted);
        let acc = accounts.entry(account).or_default();
        let balance = acc.balance.saturating_add(delta);
        tx.execute(
            "UPDATE invoices SET status = ?2, credited = ?3 WHERE id = ?1",
            params![id.as_slice(), INVOICE_GRACE, total],
        )?;
        tx.execute(
            "INSERT INTO accounts (id, balance) VALUES (?1, ?2)
             ON CONFLICT(id) DO UPDATE SET balance = excluded.balance",
            params![account.as_slice(), balance],
        )?;
        tx.execute(
            "INSERT INTO counters (name, value) VALUES (?1, ?2)
             ON CONFLICT(name) DO UPDATE SET value = value + excluded.value",
            params![TO_CONVERT, to_convert],
        )?;
        tx.commit()?;
        acc.balance = balance;
        Ok(Some(balance))
    }

    /// Fin du délai de grâce : le lien avec le compte est effacé et l'adresse peut être balayée.
    pub fn unlink_invoice(&self, id: &[u8; 16]) {
        if let Ok(db) = self.db.lock() {
            let _ = db.execute(
                "UPDATE invoices SET status = ?2, account = NULL WHERE id = ?1 AND status = ?3",
                params![id.as_slice(), INVOICE_SWEEPABLE, INVOICE_GRACE],
            );
        }
    }

    /// Termine tout de suite le délai de grâce des dépôts crédités dont le devis a expiré avant
    /// `now` (balayage forcé par l'admin). Un complément envoyé plus tard à ces adresses ne sera
    /// plus crédité. Renvoie le nombre de dépôts concernés.
    pub fn end_grace(&self, now: u64) -> usize {
        self.db.lock().ok().map_or(0, |db| {
            db.execute(
                "UPDATE invoices SET status = ?1, account = NULL
                 WHERE status = ?2 AND expires_at < ?3",
                params![INVOICE_SWEEPABLE, INVOICE_GRACE, now as i64],
            )
            .unwrap_or(0)
        })
    }

    /// Oublie un devis jamais payé.
    pub fn forget_invoice(&self, id: &[u8; 16]) {
        if let Ok(db) = self.db.lock() {
            let _ = db.execute(
                "DELETE FROM invoices WHERE id = ?1 AND status = ?2",
                params![id.as_slice(), INVOICE_OPEN],
            );
        }
    }

    /// État d'un dépôt. Un dépôt encore relié à un compte n'est visible que par ce compte.
    pub fn invoice_status(&self, id: &[u8; 16], account: &AccountId) -> Option<InvoiceStatus> {
        let db = self.db.lock().ok()?;
        let (status, owner): (i64, Option<Vec<u8>>) = db
            .query_row(
                "SELECT status, account FROM invoices WHERE id = ?1",
                params![id.as_slice()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok()?;
        let mine = owner.as_deref() == Some(account.as_slice());
        match status {
            INVOICE_OPEN if mine => Some(InvoiceStatus::Pending),
            INVOICE_GRACE if mine => Some(InvoiceStatus::Credited),
            INVOICE_SWEEPABLE => Some(InvoiceStatus::Credited),
            _ => None,
        }
    }

    /// Dépôts crédités dont l'adresse n'a pas encore été balayée : (identifiant, sel).
    pub fn credited_invoices(&self, method: &str) -> Vec<([u8; 16], [u8; 32])> {
        let Ok(db) = self.db.lock() else {
            return Vec::new();
        };
        let Ok(mut stmt) =
            db.prepare("SELECT id, salt FROM invoices WHERE method = ?1 AND status = 1 LIMIT 50")
        else {
            return Vec::new();
        };
        stmt.query_map(params![method], |r| {
            Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?))
        })
        .map(|rows| {
            rows.filter_map(Result::ok)
                .filter_map(|(i, s)| Some((i.try_into().ok()?, s.try_into().ok()?)))
                .collect()
        })
        .unwrap_or_default()
    }

    /// Adresse balayée : la ligne disparaît.
    pub fn forget_swept(&self, id: &[u8; 16]) {
        if let Ok(db) = self.db.lock() {
            let _ = db.execute(
                "DELETE FROM invoices WHERE id = ?1 AND status = 1",
                params![id.as_slice()],
            );
        }
    }

    /// Ajoute `delta` (positif ou négatif) à un compteur.
    #[cfg(test)]
    pub fn counter_add(&self, name: &str, delta: i64) -> rusqlite::Result<()> {
        self.db.lock().map_err(|_| poisoned())?.execute(
            "INSERT INTO counters (name, value) VALUES (?1, ?2)
             ON CONFLICT(name) DO UPDATE SET value = value + excluded.value",
            params![name, delta],
        )?;
        Ok(())
    }

    /// Somme des soldes positifs : l'argent que les utilisateurs peuvent encore dépenser.
    pub fn total_balances(&self) -> i64 {
        let on_accounts: i64 = self
            .accounts
            .lock()
            .map(|a| a.values().map(|x| x.balance.max(0)).sum())
            .unwrap_or(0);
        // Les crédits anonymes en circulation sont encore dus : ils reviendront sur un compte.
        on_accounts + self.counter(CREDITS_OUTSTANDING).max(0)
    }

    /// Crédits anonymes, retrait : débite `amount` du compte et enregistre la réponse signée
    /// sous `request_id`. Le même `request_id` rejoué par le même compte renvoie la même réponse
    /// sans débiter de nouveau (réponse perdue en route). `sign` n'est appelé qu'une fois les
    /// fonds vérifiés ; il produit la réponse (signatures aveugles).
    pub fn issue_credits(
        &self,
        id: &AccountId,
        request_id: &[u8; 16],
        amount: i64,
        now: u64,
        sign: impl FnOnce() -> Result<String, String>,
    ) -> Result<String, IssueError> {
        if amount <= 0 {
            return Err(IssueError::Invalid);
        }
        if let Some((owner, response)) =
            self.issued(request_id).map_err(|_| IssueError::Internal)?
        {
            return if owner.as_slice() == id.as_slice() {
                Ok(response)
            } else {
                Err(IssueError::Invalid)
            };
        }
        // Vérification rapide avant de signer (la signature coûte du calcul).
        match self.balance(id) {
            Some((_, available)) if available >= amount => {}
            Some(_) => return Err(IssueError::InsufficientBalance),
            None => return Err(IssueError::UnknownAccount),
        }
        let response = sign().map_err(IssueError::Signing)?;
        let mut accounts = self.accounts.lock().map_err(|_| IssueError::Internal)?;
        let acc = accounts.get_mut(id).ok_or(IssueError::UnknownAccount)?;
        // Re-vérifié sous le verrou : un flux a pu réserver entre-temps.
        if acc.balance - acc.held < amount {
            return Err(IssueError::InsufficientBalance);
        }
        let balance = acc.balance - amount;
        let mut db = self.db.lock().map_err(|_| IssueError::Internal)?;
        let tx = db.transaction().map_err(|_| IssueError::Internal)?;
        // `None` : retrait enregistré ; `Some` : déjà enregistré par une demande simultanée.
        let earlier = (|| -> rusqlite::Result<Option<(Vec<u8>, String)>> {
            // Les réponses gardées ne servent qu'à rejouer un retrait récent.
            tx.execute(
                "DELETE FROM credit_issues WHERE at < ?1",
                params![now.saturating_sub(ISSUE_REPLAY_SECS) as i64],
            )?;
            let fresh = tx.execute(
                "INSERT OR IGNORE INTO credit_issues (request_id, account, response, at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![request_id.as_slice(), id.as_slice(), response, now as i64],
            )? == 1;
            if !fresh {
                return tx
                    .query_row(
                        "SELECT account, response FROM credit_issues WHERE request_id = ?1",
                        params![request_id.as_slice()],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .map(Some);
            }
            tx.execute(
                "UPDATE accounts SET balance = ?2 WHERE id = ?1",
                params![id.as_slice(), balance],
            )?;
            tx.execute(
                "INSERT INTO counters (name, value) VALUES (?1, ?2)
                 ON CONFLICT(name) DO UPDATE SET value = value + excluded.value",
                params![CREDITS_OUTSTANDING, amount],
            )?;
            Ok(None)
        })()
        .map_err(|_| IssueError::Internal)?;
        if let Some((owner, stored)) = earlier {
            // Même demande arrivée deux fois en même temps : la première a débité, celle-ci
            // renvoie la même réponse (le client a pu abandonner la première).
            return if owner.as_slice() == id.as_slice() {
                Ok(stored)
            } else {
                Err(IssueError::Invalid)
            };
        }
        tx.commit().map_err(|_| IssueError::Internal)?;
        acc.balance = balance;
        Ok(response)
    }

    /// Des crédits anonymes ont-ils déjà été émis ou déposés avec ce registre ? En cas de doute,
    /// oui : mieux vaut refuser de démarrer que créer de nouvelles clés.
    pub fn credits_in_use(&self) -> bool {
        let Ok(db) = self.db.lock() else {
            return true;
        };
        let any = |sql: &str| {
            db.prepare(sql)
                .and_then(|mut st| st.exists([]))
                .unwrap_or(true)
        };
        any("SELECT 1 FROM credit_spent LIMIT 1")
            || any("SELECT 1 FROM credit_issues LIMIT 1")
            || any("SELECT 1 FROM counters WHERE name = 'credits_outstanding' AND value != 0")
    }

    fn issued(&self, request_id: &[u8; 16]) -> rusqlite::Result<Option<(Vec<u8>, String)>> {
        let db = self.db.lock().map_err(|_| poisoned())?;
        match db.query_row(
            "SELECT account, response FROM credit_issues WHERE request_id = ?1",
            params![request_id.as_slice()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        ) {
            Ok(v) => Ok(Some(v)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Crédits anonymes, dépôt : note chaque jeton comme dépensé et crédite le compte (créé au
    /// besoin), en une seule transaction. Un jeton déjà dépensé annule tout et renvoie sa
    /// position. Renvoie le nouveau solde.
    pub fn redeem_credits(
        &self,
        id: &AccountId,
        spent: &[[u8; 32]],
        amount: i64,
    ) -> Result<i64, RedeemError> {
        let mut accounts = self.accounts.lock().map_err(|_| RedeemError::Internal)?;
        let current = accounts.get(id).map_or(0, |a| a.balance);
        let balance = current.saturating_add(amount);
        let mut db = self.db.lock().map_err(|_| RedeemError::Internal)?;
        let tx = db.transaction().map_err(|_| RedeemError::Internal)?;
        for (i, s) in spent.iter().enumerate() {
            let fresh = tx
                .execute(
                    "INSERT OR IGNORE INTO credit_spent (id) VALUES (?1)",
                    params![s.as_slice()],
                )
                .map_err(|_| RedeemError::Internal)?
                == 1;
            if !fresh {
                // La transaction est annulée en sortant : aucun jeton n'est consommé.
                return Err(RedeemError::AlreadySpent(i));
            }
        }
        tx.execute(
            "INSERT INTO accounts (id, balance) VALUES (?1, ?2)
             ON CONFLICT(id) DO UPDATE SET balance = excluded.balance",
            params![id.as_slice(), balance],
        )
        .map_err(|_| RedeemError::Internal)?;
        tx.execute(
            "INSERT INTO counters (name, value) VALUES (?1, ?2)
             ON CONFLICT(name) DO UPDATE SET value = value + excluded.value",
            params![CREDITS_OUTSTANDING, -amount],
        )
        .map_err(|_| RedeemError::Internal)?;
        tx.commit().map_err(|_| RedeemError::Internal)?;
        accounts.entry(*id).or_default().balance = balance;
        Ok(balance)
    }

    /// Ajoute une ligne à l'historique de trésorerie.
    pub fn log_treasury(
        &self,
        kind: &str,
        chain: &str,
        amount: &str,
        tx: Option<&str>,
        note: &str,
    ) {
        if let Ok(db) = self.db.lock() {
            let at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let _ = db.execute(
                "INSERT INTO treasury_log (at, kind, chain, amount, tx, note)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![at, kind, chain, amount, tx, note],
            );
        }
    }

    /// Dernières lignes de l'historique de trésorerie.
    pub fn treasury_log(&self, limit: usize) -> Vec<serde_json::Value> {
        let Ok(db) = self.db.lock() else {
            return Vec::new();
        };
        let Ok(mut stmt) = db.prepare(
            "SELECT at, kind, chain, amount, tx, note FROM treasury_log
             ORDER BY rowid DESC LIMIT ?1",
        ) else {
            return Vec::new();
        };
        stmt.query_map(params![limit as i64], |r| {
            Ok(serde_json::json!({
                "at": r.get::<_, i64>(0)?,
                "kind": r.get::<_, String>(1)?,
                "chain": r.get::<_, String>(2)?,
                "amount": r.get::<_, String>(3)?,
                "tx": r.get::<_, Option<String>>(4)?,
                "note": r.get::<_, Option<String>>(5)?,
            }))
        })
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    /// Conversion envoyée : la part Chutes quitte `to_convert`, et la conversion attend que son
    /// TAO arrive sur le portefeuille chaud.
    pub fn open_conversion(
        &self,
        route: &str,
        amount: i64,
        expected_gwei: i64,
        now: u64,
    ) -> rusqlite::Result<()> {
        let mut db = self.db.lock().map_err(|_| poisoned())?;
        let tx = db.transaction()?;
        tx.execute(
            "INSERT INTO conversions (route, amount, expected_gwei, opened_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![route, amount, expected_gwei, now as i64],
        )?;
        tx.execute(
            "INSERT INTO counters (name, value) VALUES (?1, ?2)
             ON CONFLICT(name) DO UPDATE SET value = value + excluded.value",
            params![TO_CONVERT, -amount],
        )?;
        tx.commit()
    }

    /// Rapproche le TAO arrivé (`arrived_gwei`, depuis le dernier appel) des conversions en
    /// cours, de la plus ancienne à la plus récente : une conversion est livrée quand le TAO
    /// arrivé couvre 97 % de ce qu'elle annonçait. Une conversion non livrée après `timeout`
    /// secondes est jugée remboursée (l'USDC revient au portefeuille chaud) : sa part Chutes est
    /// remise dans `to_convert`. Renvoie les conversions remises : (route, montant).
    pub fn settle_conversions(
        &self,
        arrived_gwei: i64,
        now: u64,
        timeout: u64,
    ) -> rusqlite::Result<Vec<(String, i64)>> {
        let mut db = self.db.lock().map_err(|_| poisoned())?;
        let tx = db.transaction()?;
        let open: Vec<(i64, String, i64, i64, i64)> = {
            let mut stmt = tx.prepare(
                "SELECT id, route, amount, expected_gwei, opened_at FROM conversions ORDER BY id",
            )?;
            stmt.query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<rusqlite::Result<_>>()?
        };
        let mut pool: i64 = tx
            .query_row(
                "SELECT value FROM counters WHERE name = ?1",
                params![TAO_ARRIVED],
                |r| r.get(0),
            )
            .unwrap_or(0);
        // Du TAO arrivé sans conversion en cours (autre source) ne compte pour rien.
        pool = if open.is_empty() {
            0
        } else {
            pool.saturating_add(arrived_gwei.max(0))
        };
        let mut restored = Vec::new();
        for (id, route, amount, expected, opened_at) in open {
            if pool >= expected * 97 / 100 {
                pool = (pool - expected).max(0);
                tx.execute("DELETE FROM conversions WHERE id = ?1", params![id])?;
            } else if now.saturating_sub(opened_at as u64) > timeout {
                tx.execute("DELETE FROM conversions WHERE id = ?1", params![id])?;
                tx.execute(
                    "INSERT INTO counters (name, value) VALUES (?1, ?2)
                     ON CONFLICT(name) DO UPDATE SET value = value + excluded.value",
                    params![TO_CONVERT, amount],
                )?;
                restored.push((route, amount));
            } else {
                // Les plus récentes attendent leur tour : le TAO arrive dans l'ordre d'envoi.
                break;
            }
        }
        tx.execute(
            "INSERT INTO counters (name, value) VALUES (?1, ?2)
             ON CONFLICT(name) DO UPDATE SET value = excluded.value",
            params![TAO_ARRIVED, pool],
        )?;
        tx.commit()?;
        Ok(restored)
    }

    /// Valeur d'un compteur, en nano-dollars.
    pub fn counter(&self, name: &str) -> i64 {
        self.db
            .lock()
            .ok()
            .and_then(|db| {
                db.query_row(
                    "SELECT value FROM counters WHERE name = ?1",
                    params![name],
                    |r| r.get(0),
                )
                .ok()
            })
            .unwrap_or(0)
    }

    /// Rend une réserve sans rien débiter (requête refusée avant toute réponse).
    pub fn release(&self, id: &AccountId, held: i64) {
        if let Ok(mut accounts) = self.accounts.lock()
            && let Some(acc) = accounts.get_mut(id)
        {
            acc.held = (acc.held - held).max(0);
        }
    }

    /// Fin d'un flux : rend la réserve, débite le prix et ajoute le découpage aux cumuls du jour,
    /// le tout dans une seule transaction.
    pub fn settle(&self, id: &AccountId, held: i64, split: Split, epoch: u64) {
        let Ok(mut accounts) = self.accounts.lock() else {
            return;
        };
        let Some(acc) = accounts.get_mut(id) else {
            return;
        };
        acc.held = (acc.held - held).max(0);
        let balance = acc.balance - split.revenue;
        let written = self.db.lock().ok().and_then(|mut db| {
            let tx = db.transaction().ok()?;
            tx.execute(
                "UPDATE accounts SET balance = ?2 WHERE id = ?1",
                params![id.as_slice(), balance],
            )
            .ok()?;
            // La moitié du prix payé a été convertie au dépôt ; si Chutes coûte plus (modèles
            // ×1,5), le complément s'ajoute au montant à convertir.
            let complement = (split.chutes - split.revenue / 2).max(0);
            if complement > 0 {
                tx.execute(
                    "INSERT INTO counters (name, value) VALUES (?1, ?2)
                     ON CONFLICT(name) DO UPDATE SET value = value + excluded.value",
                    params![TO_CONVERT, complement],
                )
                .ok()?;
            }
            tx.execute(
                "INSERT INTO epochs (epoch, requests, revenue, chutes, mycel, miners)
                 VALUES (?1, 1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(epoch) DO UPDATE SET
                     requests = requests + 1,
                     revenue  = revenue + excluded.revenue,
                     chutes   = chutes + excluded.chutes,
                     mycel    = mycel + excluded.mycel,
                     miners   = miners + excluded.miners",
                params![
                    epoch as i64,
                    split.revenue,
                    split.chutes,
                    split.mycel,
                    split.miners
                ],
            )
            .ok()?;
            tx.commit().ok()
        });
        // Le solde en mémoire suit toujours le débit, même si l'écriture a échoué : mieux vaut
        // un écart avec le disque (rattrapé au prochain débit réussi) qu'un crédit gratuit.
        if written.is_none() {
            eprintln!("base des soldes : écriture d'un débit impossible");
        }
        acc.balance = balance;
    }

    /// Dernières périodes, de la plus récente à la plus ancienne.
    pub fn epochs(&self, limit: usize) -> Vec<Epoch> {
        let Ok(db) = self.db.lock() else {
            return Vec::new();
        };
        let Ok(mut stmt) = db.prepare(
            "SELECT epoch, requests, revenue, chutes, mycel, miners
             FROM epochs ORDER BY epoch DESC LIMIT ?1",
        ) else {
            return Vec::new();
        };
        stmt.query_map(params![limit as i64], |r| {
            Ok(Epoch {
                epoch: r.get::<_, i64>(0)? as u64,
                requests: r.get::<_, i64>(1)? as u64,
                revenue: r.get(2)?,
                chutes: r.get(3)?,
                mycel: r.get(4)?,
                miners: r.get(5)?,
            })
        })
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    /// Cagnotte des mineurs accumulée sur les jours `[from, to)` (périodes d'un jour).
    pub fn miners_pool(&self, from_day: u64, to_day: u64) -> i64 {
        let Ok(db) = self.db.lock() else {
            return 0;
        };
        db.query_row(
            "SELECT COALESCE(SUM(miners), 0) FROM epochs WHERE epoch >= ?1 AND epoch < ?2",
            params![from_day as i64, to_day as i64],
            |r| r.get(0),
        )
        .unwrap_or(0)
    }

    /// Cumuls d'une période donnée.
    #[cfg(test)]
    pub fn epoch(&self, epoch: u64) -> Option<Epoch> {
        let db = self.db.lock().ok()?;
        db.query_row(
            "SELECT epoch, requests, revenue, chutes, mycel, miners FROM epochs WHERE epoch = ?1",
            params![epoch as i64],
            |r| {
                Ok(Epoch {
                    epoch: r.get::<_, i64>(0)? as u64,
                    requests: r.get::<_, i64>(1)? as u64,
                    revenue: r.get(2)?,
                    chutes: r.get(3)?,
                    mycel: r.get(4)?,
                    miners: r.get(5)?,
                })
            },
        )
        .ok()
    }
}

fn poisoned() -> rusqlite::Error {
    rusqlite::Error::InvalidParameterName("verrou empoisonné".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Un sel distinct par devis, comme en vrai (chaque devis tire le sien au hasard).
    fn salt_for(invoice: &[u8; 16]) -> [u8; 32] {
        let mut salt = [0u8; 32];
        salt[..16].copy_from_slice(invoice);
        salt
    }

    #[test]
    fn one_open_quote_per_deposit_address() {
        let l = Ledger::in_memory();
        let id = account_id("jeton");
        let exp = crate::invoices::unix_now() + 900;
        let salt = [5u8; 32];
        assert!(
            l.create_invoice(&[1; 16], &salt, "ethereum:usdc", &id, 1, 1, 0, exp)
                .unwrap()
        );
        // Même adresse (même sel, même moyen) encore surveillée : refusé.
        assert!(
            !l.create_invoice(&[2; 16], &salt, "ethereum:usdc", &id, 1, 1, 0, exp)
                .unwrap()
        );
        // Autre moyen de paiement : autre adresse, accepté.
        assert!(
            l.create_invoice(&[3; 16], &salt, "robinhood:usdg", &id, 1, 1, 0, exp)
                .unwrap()
        );
    }

    #[test]
    fn prices_follow_chutes_with_multiplier() {
        // Kimi K2.6 : 0,39 / 1,80 $ par million → ×2.
        let p = Price::from_chutes(0.39, 1.80).unwrap();
        assert_eq!(p.multiplier, 2.0);
        // 1 million de jetons d'entrée : 0,39 $ chez Chutes, 0,78 $ pour l'utilisateur.
        assert_eq!(p.chutes_cost(1_000_000, 0), 390_000_000);
        assert_eq!(p.revenue(1_000_000, 0), 780_000_000);
        // Kimi K3 : 1,85 / 9,50 $ → ×1,5.
        assert_eq!(Price::from_chutes(1.85, 9.5).unwrap().multiplier, 1.5);
        assert!(Price::from_chutes(f64::NAN, 1.0).is_none());
        assert!(Price::from_chutes(-1.0, 1.0).is_none());
    }

    #[test]
    fn split_gives_25_percent_of_margin_to_miners() {
        let p = Price::from_chutes(0.39, 1.80).unwrap();
        let s = p.split(1_000_000, 0);
        assert_eq!(s.chutes, 390_000_000);
        assert_eq!(s.revenue, 780_000_000);
        assert_eq!(s.miners, 97_500_000);
        assert_eq!(s.mycel, 292_500_000);
        assert_eq!(s.revenue, s.chutes + s.mycel + s.miners);
        // Petits montants : la somme tombe toujours juste.
        let s = p.split(7, 3);
        assert_eq!(s.revenue, s.chutes + s.mycel + s.miners);
    }

    #[test]
    fn models_catalogue_is_parsed() {
        let doc = serde_json::json!({"data": [
            {"chute_id": "a", "pricing": {"prompt": 0.25, "completion": 2.0}},
            {"chute_id": "b", "pricing": {"prompt": "x"}},
            {"id": "sans chute"}
        ]});
        let prices = Prices::default();
        assert_eq!(prices.update_from_models(&doc), 1);
        assert_eq!(prices.get("a").unwrap().chutes_out, 2000.0);
        // Un catalogue vide ne remplace pas les prix connus.
        assert_eq!(
            prices.update_from_models(&serde_json::json!({"data": []})),
            0
        );
        assert!(prices.get("a").is_some());
    }

    #[test]
    fn hold_extend_settle() {
        let l = Ledger::in_memory();
        let id = account_id("jeton");
        assert_eq!(l.hold(&id, 1, 1), Err(HoldError::UnknownAccount));
        l.credit(&id, 1000).unwrap();
        // Pas assez pour le minimum.
        assert_eq!(l.hold(&id, 2000, 3000), Err(HoldError::InsufficientBalance));
        // On réserve au plus le disponible.
        let held = l.hold(&id, 100, 600).unwrap();
        assert_eq!(held, 600);
        assert_eq!(l.balance(&id), Some((1000, 400)));
        // Une deuxième requête ne peut prendre que ce qui reste.
        assert_eq!(l.hold(&id, 100, 600), Ok(400));
        assert_eq!(l.extend(&id, 50), 0);
        let split = Split {
            revenue: 700,
            chutes: 350,
            mycel: 210,
            miners: 140,
        };
        l.settle(&id, 600, split, 7);
        l.settle(&id, 400, Split::default(), 7);
        assert_eq!(l.balance(&id), Some((300, 300)));
        let e = l.epoch(7).unwrap();
        assert_eq!((e.requests, e.revenue, e.miners), (2, 700, 140));
    }

    #[test]
    fn invoices_are_credited_once_and_unlinked() {
        let l = Ledger::in_memory();
        let id = account_id("jeton");
        let inv = [1u8; 16];
        assert!(
            l.create_invoice(
                &inv,
                &[2; 32],
                "ethereum:usdc",
                &id,
                101_190_000,
                100 * NANO,
                NANO,
                crate::invoices::unix_now() + 900,
            )
            .unwrap()
        );
        assert_eq!(l.pending_invoices("ethereum:usdc").len(), 1);
        assert!(l.pending_invoices("robinhood:usdg").is_empty());
        assert_eq!(l.invoice_status(&inv, &id), Some(InvoiceStatus::Pending));
        // Un autre compte ne voit pas un dépôt en attente.
        assert_eq!(l.invoice_status(&inv, &account_id("autre")), None);
        assert_eq!(
            l.credit_invoice(&inv, 100 * NANO).unwrap(),
            Some(100 * NANO)
        );
        // Même total : rien de plus.
        assert_eq!(l.credit_invoice(&inv, 100 * NANO).unwrap(), None);
        assert_eq!(l.balance(&id), Some((100 * NANO, 100 * NANO)));
        // Délai de grâce : toujours surveillé, toujours relié, pas encore à balayer.
        let p = l.pending_invoices("ethereum:usdc");
        assert_eq!(p.len(), 1);
        assert!(p[0].paid);
        assert_eq!(p[0].credited, 100 * NANO);
        assert!(l.credited_invoices("ethereum:usdc").is_empty());
        assert_eq!(l.invoice_status(&inv, &id), Some(InvoiceStatus::Credited));
        assert_eq!(l.invoice_status(&inv, &account_id("autre")), None);
        // Un complément de 10 $ : seul l'écart est crédité.
        assert_eq!(
            l.credit_invoice(&inv, 110 * NANO).unwrap(),
            Some(110 * NANO)
        );
        // Fin du délai : lien effacé, adresse à balayer, plus de crédit possible.
        l.unlink_invoice(&inv);
        assert!(l.pending_invoices("ethereum:usdc").is_empty());
        assert_eq!(l.credited_invoices("ethereum:usdc").len(), 1);
        assert_eq!(l.credit_invoice(&inv, 200 * NANO).unwrap(), None);
        assert_eq!(l.invoice_status(&inv, &id), Some(InvoiceStatus::Credited));
        assert_eq!(l.balance(&id), Some((110 * NANO, 110 * NANO)));
        // La moitié part à la conversion, plus les frais de conversion payés par le client.
        assert_eq!(l.counter(TO_CONVERT), 56 * NANO);
        // Usage d'un gros modèle (Chutes = 2/3 du prix) : le complément s'ajoute.
        let held = l.hold(&id, 1, 30 * NANO).unwrap();
        l.settle(
            &id,
            held,
            Split {
                revenue: 30 * NANO,
                chutes: 20 * NANO,
                mycel: 6 * NANO,
                miners: 4 * NANO,
            },
            1,
        );
        assert_eq!(l.counter(TO_CONVERT), 61 * NANO);
    }

    #[test]
    fn grace_can_be_ended_early_for_expired_quotes() {
        let l = Ledger::in_memory();
        let id = account_id("jeton");
        l.create_invoice(
            &[1; 16],
            &salt_for(&[1; 16]),
            "ethereum:usdc",
            &id,
            1,
            NANO,
            0,
            100,
        )
        .unwrap();
        l.create_invoice(
            &[2; 16],
            &salt_for(&[2; 16]),
            "ethereum:usdc",
            &id,
            1,
            NANO,
            0,
            900,
        )
        .unwrap();
        l.credit_invoice(&[1; 16], NANO).unwrap();
        l.credit_invoice(&[2; 16], NANO).unwrap();
        // Seul le devis expiré (100 < 500) sort du délai de grâce.
        assert_eq!(l.end_grace(500), 1);
        assert_eq!(l.credited_invoices("ethereum:usdc").len(), 1);
        assert_eq!(l.pending_invoices("ethereum:usdc").len(), 1);
    }

    #[test]
    fn conversion_fees_follow_the_credit() {
        // Devis de 100 $ avec 1,20 $ de frais de conversion.
        let f = |b, a| conversion_fee_share(1_200_000_000, b * NANO, a * NANO, 100 * NANO);
        assert_eq!(f(0, 100), 1_200_000_000);
        assert_eq!(f(0, 50) + f(50, 100), 1_200_000_000);
        // Au-delà du devis (trop payé), pas de frais en plus.
        assert_eq!(f(100, 150), 0);
        assert_eq!(conversion_fee_share(0, 0, NANO, NANO), 0);
    }

    #[test]
    fn open_quotes_are_capped_per_account() {
        let l = Ledger::in_memory();
        let id = account_id("jeton");
        let exp = crate::invoices::unix_now() + 900;
        for i in 0..MAX_OPEN_QUOTES_PER_ACCOUNT {
            let inv = [i as u8; 16];
            assert!(
                l.create_invoice(&inv, &salt_for(&inv), "ethereum:usdc", &id, 1, 1, 0, exp)
                    .unwrap()
            );
        }
        assert!(
            !l.create_invoice(
                &[9; 16],
                &salt_for(&[9; 16]),
                "ethereum:usdc",
                &id,
                1,
                1,
                0,
                exp
            )
            .unwrap()
        );
        // Un autre compte n'est pas gêné.
        let other = account_id("autre");
        assert!(
            l.create_invoice(
                &[8; 16],
                &salt_for(&[8; 16]),
                "ethereum:usdc",
                &other,
                1,
                1,
                0,
                exp
            )
            .unwrap()
        );
        // Un devis payé ne compte plus.
        l.credit_invoice(&[0; 16], NANO).unwrap();
        assert!(
            l.create_invoice(
                &[7; 16],
                &salt_for(&[7; 16]),
                "ethereum:usdc",
                &id,
                1,
                1,
                0,
                exp
            )
            .unwrap()
        );
    }

    #[test]
    fn api_keys_reach_the_same_account() {
        let l = Ledger::in_memory();
        let owner = account_id("compte-principal-compte-principal");
        l.credit(&owner, NANO).unwrap();
        let k1 = account_id("mk_cle-une-cle-une-cle-une-cle-une");
        assert!(l.create_api_key(&owner, &k1, "serveur", 10).unwrap());
        assert_eq!(l.resolve(&k1), Some(owner));
        assert_eq!(l.resolve(&owner), Some(owner));
        assert_eq!(
            l.resolve(&account_id("inconnu-inconnu-inconnu-inconnu")),
            None
        );
        let listed = l.list_api_keys(&owner);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].1, "serveur");
        // Un autre compte ne peut pas la révoquer.
        let other = account_id("autre-autre-autre-autre-autre-autre");
        assert!(!l.revoke_api_key(&other, &listed[0].0).unwrap());
        assert!(l.revoke_api_key(&owner, &listed[0].0).unwrap());
        assert_eq!(l.resolve(&k1), None);
    }

    #[test]
    fn free_trial_is_small_spaced_and_capped() {
        let l = Ledger::in_memory();
        let a = account_id("nouveau-compte-nouveau-compte-nouv");
        let t = 1_000_000;
        // Compte neuf : créé et crédité du montant gratuit.
        assert_eq!(l.claim_free(&a, t), Ok(FREE_GRANT));
        assert_eq!(l.balance(&a), Some((FREE_GRANT, FREE_GRANT)));
        // Pas avant 48 h.
        assert_eq!(l.claim_free(&a, t + 10), Err(FreeError::NotNeeded));
        // Une réponse consomme presque tout : réserve, puis débit réel (comme la passerelle).
        let held = l.hold(&a, 1, FREE_GRANT).unwrap();
        l.settle(
            &a,
            held,
            Split {
                revenue: FREE_GRANT - 1_000_000,
                ..Default::default()
            },
            1,
        );
        assert_eq!(l.balance(&a), Some((1_000_000, 1_000_000)));
        assert_eq!(
            l.claim_free(&a, t + 3600),
            Err(FreeError::NotYet(t + FREE_EVERY_SECS))
        );
        // Après 48 h : complété jusqu'au montant gratuit, pas plus.
        assert_eq!(
            l.claim_free(&a, t + FREE_EVERY_SECS),
            Ok(FREE_GRANT - 1_000_000)
        );
        // Un compte payant ne reçoit rien.
        let rich = account_id("compte-payant-compte-payant-compt");
        l.credit(&rich, NANO).unwrap();
        assert_eq!(l.claim_free(&rich, t), Err(FreeError::NotNeeded));
        // Plafond global du jour.
        let n = FREE_DAILY_CAP / FREE_GRANT;
        let day = 200 * 86_400;
        for i in 0..n {
            assert!(
                l.claim_free(&account_id(&format!("bot-{i:040}")), day)
                    .is_ok()
            );
        }
        assert_eq!(
            l.claim_free(&account_id("un-de-trop-un-de-trop-un-de-trop"), day),
            Err(FreeError::Exhausted)
        );
        // Le lendemain, ça repart.
        assert!(
            l.claim_free(
                &account_id("un-de-trop-un-de-trop-un-de-trop"),
                day + 86_400
            )
            .is_ok()
        );
    }

    #[test]
    fn deleting_an_account_removes_its_keys() {
        let l = Ledger::in_memory();
        let a = account_id("a-supprimer-a-supprimer-a-supprimer");
        l.credit(&a, 2 * NANO).unwrap();
        let k = account_id("mk_cle-de-a-cle-de-a-cle-de-a-cle");
        l.create_api_key(&a, &k, "x", 1).unwrap();
        assert_eq!(l.delete_account(&a), Ok(2 * NANO));
        assert!(!l.exists(&a));
        assert_eq!(l.resolve(&k), None);
        assert!(l.list_api_keys(&a).is_empty());
        assert_eq!(l.delete_account(&a), Err(HoldError::UnknownAccount));
    }

    #[test]
    fn anonymous_credits_move_money_once() {
        let l = Ledger::in_memory();
        let payer = account_id("payeur-payeur-payeur-payeur-payeur");
        let user = account_id("autre-compte-autre-compte-autre-co");
        l.credit(&payer, 10 * NANO).unwrap();
        let sign = || Ok::<_, String>("signatures".to_string());
        // Retrait de 6 $ : le compte baisse, la somme reste due (en circulation).
        let r = l
            .issue_credits(&payer, &[1; 16], 6 * NANO, 1_000, sign)
            .unwrap();
        assert_eq!(r, "signatures");
        assert_eq!(l.balance(&payer), Some((4 * NANO, 4 * NANO)));
        assert_eq!(l.total_balances(), 10 * NANO);
        // Rejoué (réponse perdue) : même réponse, pas de second débit, pas de nouvelle signature.
        let again = l
            .issue_credits(&payer, &[1; 16], 6 * NANO, 1_001, || {
                panic!("signé deux fois")
            })
            .unwrap();
        assert_eq!(again, "signatures");
        assert_eq!(l.balance(&payer), Some((4 * NANO, 4 * NANO)));
        // Le même identifiant présenté par un autre compte est refusé.
        l.credit(&user, NANO).unwrap();
        assert_eq!(
            l.issue_credits(&user, &[1; 16], NANO, 1_002, sign),
            Err(IssueError::Invalid)
        );
        // Pas assez de fonds.
        assert_eq!(
            l.issue_credits(&payer, &[2; 16], 5 * NANO, 1_003, sign),
            Err(IssueError::InsufficientBalance)
        );
        // Dépôt sur un compte neuf : créé et crédité.
        let fresh = account_id("compte-neuf-compte-neuf-compte-neu");
        assert_eq!(
            l.redeem_credits(&fresh, &[[7; 32], [8; 32]], 6 * NANO),
            Ok(6 * NANO)
        );
        assert_eq!(l.counter(CREDITS_OUTSTANDING), 0);
        // Un jeton déjà dépensé annule tout le dépôt.
        assert_eq!(
            l.redeem_credits(&fresh, &[[9; 32], [8; 32]], 2 * NANO),
            Err(RedeemError::AlreadySpent(1))
        );
        assert_eq!(l.balance(&fresh), Some((6 * NANO, 6 * NANO)));
        // [9; 32] n'a pas été consommé par le dépôt annulé.
        assert_eq!(l.redeem_credits(&fresh, &[[9; 32]], NANO), Ok(7 * NANO));
    }

    #[test]
    fn undelivered_conversions_are_converted_again() {
        let l = Ledger::in_memory();
        l.counter_add(TO_CONVERT, 300 * NANO).unwrap();
        // Deux conversions de 100 $ : 0,5 TAO chacune annoncée.
        l.open_conversion("TAO Intents", 100 * NANO, 500_000_000, 1_000)
            .unwrap();
        l.open_conversion("ChangeNOW", 100 * NANO, 500_000_000, 1_010)
            .unwrap();
        assert_eq!(l.counter(TO_CONVERT), 100 * NANO);
        // La première livre 0,49 TAO (98 % : livrée) ; la seconde rien.
        assert!(
            l.settle_conversions(490_000_000, 2_000, 3_600)
                .unwrap()
                .is_empty()
        );
        // Du TAO qui n'est pas encore assez : on attend.
        assert!(
            l.settle_conversions(100_000_000, 3_000, 3_600)
                .unwrap()
                .is_empty()
        );
        // Délai dépassé : la seconde est remise à convertir.
        let r = l.settle_conversions(0, 1_010 + 3_601, 3_600).unwrap();
        assert_eq!(r, vec![("ChangeNOW".to_string(), 100 * NANO)]);
        assert_eq!(l.counter(TO_CONVERT), 200 * NANO);
        // Plus rien en cours : le TAO d'une autre source ne compte pas pour la suite.
        l.settle_conversions(900_000_000, 9_000, 3_600).unwrap();
        assert_eq!(l.counter(TAO_ARRIVED), 0);
    }

    #[test]
    fn newcomer_quotes_cannot_block_existing_accounts() {
        let l = Ledger::in_memory();
        let exp = crate::invoices::unix_now() + 900;
        for i in 0..MAX_OPEN_NEWCOMER_INVOICES {
            let mut inv = [0u8; 16];
            inv[..8].copy_from_slice(&i.to_le_bytes());
            let who = account_id(&format!("inconnu-{i}"));
            assert!(
                l.create_invoice(&inv, &salt_for(&inv), "ethereum:usdc", &who, 1, 1, 0, exp)
                    .unwrap()
            );
        }
        // Plafond des nouveaux atteint…
        let who = account_id("encore-un-inconnu");
        assert!(
            !l.create_invoice(
                &[0xee; 16],
                &salt_for(&[0xee; 16]),
                "ethereum:usdc",
                &who,
                1,
                1,
                0,
                exp
            )
            .unwrap()
        );
        // …mais un compte existant dépose toujours.
        let known = account_id("client-existant");
        l.credit(&known, NANO).unwrap();
        assert!(
            l.create_invoice(
                &[0xff; 16],
                &salt_for(&[0xff; 16]),
                "ethereum:usdc",
                &known,
                1,
                1,
                0,
                exp
            )
            .unwrap()
        );
    }

    #[test]
    fn expired_quotes_do_not_block_everyone() {
        let l = Ledger::in_memory();
        let now = crate::invoices::unix_now();
        // Beaucoup de devis expirés jamais payés (insérés directement, comme après des jours).
        {
            let db = l.db.lock().unwrap();
            for i in 0..(MAX_EXPIRED_WATCHED + 10) {
                let mut id = [0u8; 16];
                id[..8].copy_from_slice(&i.to_le_bytes());
                db.execute(
                    "INSERT INTO invoices (id, salt, method, account, send_units, credit,
                                           expires_at)
                     VALUES (?1, ?2, 'ethereum:usdc', ?3, '1', 1, ?4)",
                    params![
                        id.as_slice(),
                        [0u8; 32].as_slice(),
                        account_id("x").as_slice(),
                        (now - 1000 - i as u64) as i64
                    ],
                )
                .unwrap();
            }
        }
        let id = account_id("nouveau");
        assert!(
            l.create_invoice(
                &[0xff; 16],
                &[0; 32],
                "ethereum:usdc",
                &id,
                1,
                1,
                0,
                now + 900
            )
            .unwrap()
        );
        let expired: i64 =
            l.db.lock()
                .unwrap()
                .query_row(
                    "SELECT COUNT(*) FROM invoices WHERE status = 0 AND expires_at < ?1",
                    params![now as i64],
                    |r| r.get(0),
                )
                .unwrap();
        assert!(expired < MAX_EXPIRED_WATCHED);
    }

    #[test]
    fn balances_survive_a_restart() {
        let dir = std::env::temp_dir().join(format!("mycel-ledger-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ledger.sqlite");
        let _ = std::fs::remove_file(&path);
        let id = account_id("jeton");
        {
            let l = Ledger::open(&path).unwrap();
            l.credit(&id, 5_000).unwrap();
            let held = l.hold(&id, 1, 5_000).unwrap();
            l.settle(
                &id,
                held,
                Split {
                    revenue: 1_200,
                    ..Split::default()
                },
                1,
            );
        }
        let l = Ledger::open(&path).unwrap();
        // Les réserves en cours ne survivent pas : seul le débit compte.
        assert_eq!(l.balance(&id), Some((3_800, 3_800)));
        assert_eq!(l.epoch(1).unwrap().revenue, 1_200);
        drop(l);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
