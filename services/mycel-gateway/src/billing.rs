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
/// Part de la marge versée à la cagnotte des mineurs, en points de base (40 %).
pub const MINER_SHARE_BPS: i64 = 4_000;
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

/// Dépôt par adresse unique en attente de paiement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingInvoice {
    pub id: [u8; 16],
    pub salt: [u8; 32],
    pub send_units: u128,
    pub credit: i64,
    pub expires_at: u64,
}

/// État d'un dépôt, vu par le client.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum InvoiceStatus {
    Pending,
    Credited,
}

/// Compteur : part Chutes des dépôts et de l'usage, pas encore convertie en TAO.
pub const TO_CONVERT: &str = "to_convert";

/// Soldes (SQLite, écrits à chaque débit) et réserves (en mémoire).
pub struct Ledger {
    db: Mutex<Connection>,
    accounts: Mutex<HashMap<AccountId, Account>>,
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
             CREATE TABLE IF NOT EXISTS epochs (
                 epoch    INTEGER PRIMARY KEY,
                 requests INTEGER NOT NULL,
                 revenue  INTEGER NOT NULL,
                 chutes   INTEGER NOT NULL,
                 mycel    INTEGER NOT NULL,
                 miners   INTEGER NOT NULL
             );",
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
        Ok(Arc::new(Self {
            db: Mutex::new(conn),
            accounts: Mutex::new(accounts),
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

    /// Crédite un dépôt vérifié, une seule fois par `deposit_id`. Renvoie le nouveau solde, ou
    /// `None` si ce dépôt a déjà été crédité. Le dépôt n'est pas relié au compte dans la base.
    pub fn credit_deposit(
        &self,
        deposit_id: &[u8; 32],
        id: &AccountId,
        amount: i64,
    ) -> rusqlite::Result<Option<i64>> {
        let mut accounts = self.accounts.lock().map_err(|_| poisoned())?;
        let acc = accounts.entry(*id).or_default();
        let balance = acc.balance.saturating_add(amount);
        let mut db = self.db.lock().map_err(|_| poisoned())?;
        let tx = db.transaction()?;
        if tx.execute(
            "INSERT OR IGNORE INTO deposits (id) VALUES (?1)",
            params![deposit_id.as_slice()],
        )? == 0
        {
            return Ok(None);
        }
        tx.execute(
            "INSERT INTO accounts (id, balance) VALUES (?1, ?2)
             ON CONFLICT(id) DO UPDATE SET balance = excluded.balance",
            params![id.as_slice(), balance],
        )?;
        tx.commit()?;
        acc.balance = balance;
        Ok(Some(balance))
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
        expires_at: u64,
    ) -> rusqlite::Result<()> {
        self.db.lock().map_err(|_| poisoned())?.execute(
            "INSERT INTO invoices (id, salt, method, account, send_units, credit, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                id.as_slice(),
                salt.as_slice(),
                method,
                account.as_slice(),
                send_units.to_string(),
                credit,
                expires_at as i64
            ],
        )?;
        Ok(())
    }

    /// Dépôts en attente de paiement pour un moyen donné.
    pub fn pending_invoices(&self, method: &str) -> Vec<PendingInvoice> {
        let Ok(db) = self.db.lock() else {
            return Vec::new();
        };
        let Ok(mut stmt) = db.prepare(
            "SELECT id, salt, send_units, credit, expires_at FROM invoices
             WHERE method = ?1 AND status = 0",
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
            ))
        })
        .map(|rows| {
            rows.filter_map(Result::ok)
                .filter_map(|(id, salt, send, credit, exp)| {
                    Some(PendingInvoice {
                        id: id.try_into().ok()?,
                        salt: salt.try_into().ok()?,
                        send_units: send.parse().ok()?,
                        credit,
                        expires_at: exp as u64,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
    }

    /// Crédite un dépôt payé, une seule fois : crédit du compte, effacement du lien avec le
    /// compte, et la moitié du crédit ajoutée au montant à convertir pour Chutes (la part Chutes
    /// minimale ; le complément suit l'usage réel, voir [`Self::settle`]).
    pub fn credit_invoice(&self, id: &[u8; 16], credit: i64) -> rusqlite::Result<Option<i64>> {
        let mut accounts = self.accounts.lock().map_err(|_| poisoned())?;
        let mut db = self.db.lock().map_err(|_| poisoned())?;
        let tx = db.transaction()?;
        let account: Option<Vec<u8>> = tx
            .query_row(
                "SELECT account FROM invoices WHERE id = ?1 AND status = 0",
                params![id.as_slice()],
                |r| r.get(0),
            )
            .ok()
            .flatten();
        let Some(account) = account.and_then(|a| AccountId::try_from(a.as_slice()).ok()) else {
            return Ok(None);
        };
        let acc = accounts.entry(account).or_default();
        let balance = acc.balance.saturating_add(credit);
        tx.execute(
            "UPDATE invoices SET status = 1, account = NULL WHERE id = ?1",
            params![id.as_slice()],
        )?;
        tx.execute(
            "INSERT INTO accounts (id, balance) VALUES (?1, ?2)
             ON CONFLICT(id) DO UPDATE SET balance = excluded.balance",
            params![account.as_slice(), balance],
        )?;
        tx.execute(
            "INSERT INTO counters (name, value) VALUES (?1, ?2)
             ON CONFLICT(name) DO UPDATE SET value = value + excluded.value",
            params![TO_CONVERT, credit / 2],
        )?;
        tx.commit()?;
        acc.balance = balance;
        Ok(Some(balance))
    }

    /// Oublie un devis jamais payé.
    pub fn forget_invoice(&self, id: &[u8; 16]) {
        if let Ok(db) = self.db.lock() {
            let _ = db.execute(
                "DELETE FROM invoices WHERE id = ?1 AND status = 0",
                params![id.as_slice()],
            );
        }
    }

    /// État d'un dépôt. Un dépôt en attente n'est visible que par son compte.
    pub fn invoice_status(&self, id: &[u8; 16], account: &AccountId) -> Option<InvoiceStatus> {
        let db = self.db.lock().ok()?;
        let (status, owner): (i64, Option<Vec<u8>>) = db
            .query_row(
                "SELECT status, account FROM invoices WHERE id = ?1",
                params![id.as_slice()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok()?;
        match status {
            0 if owner.as_deref() == Some(account.as_slice()) => Some(InvoiceStatus::Pending),
            0 => None,
            _ => Some(InvoiceStatus::Credited),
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
        self.accounts
            .lock()
            .map(|a| a.values().map(|x| x.balance.max(0)).sum())
            .unwrap_or(0)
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
    fn split_gives_40_percent_of_margin_to_miners() {
        let p = Price::from_chutes(0.39, 1.80).unwrap();
        let s = p.split(1_000_000, 0);
        assert_eq!(s.chutes, 390_000_000);
        assert_eq!(s.revenue, 780_000_000);
        assert_eq!(s.miners, 156_000_000);
        assert_eq!(s.mycel, 234_000_000);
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
    fn a_deposit_is_credited_once() {
        let l = Ledger::in_memory();
        let id = account_id("jeton");
        let dep = [9u8; 32];
        assert_eq!(
            l.credit_deposit(&dep, &id, 5 * NANO).unwrap(),
            Some(5 * NANO)
        );
        assert_eq!(l.credit_deposit(&dep, &id, 5 * NANO).unwrap(), None);
        assert_eq!(l.balance(&id), Some((5 * NANO, 5 * NANO)));
    }

    #[test]
    fn invoices_are_credited_once_and_unlinked() {
        let l = Ledger::in_memory();
        let id = account_id("jeton");
        let inv = [1u8; 16];
        l.create_invoice(
            &inv,
            &[2; 32],
            "ethereum:usdc",
            &id,
            101_190_000,
            100 * NANO,
            99,
        )
        .unwrap();
        assert_eq!(l.pending_invoices("ethereum:usdc").len(), 1);
        assert!(l.pending_invoices("robinhood:usdg").is_empty());
        assert_eq!(l.invoice_status(&inv, &id), Some(InvoiceStatus::Pending));
        // Un autre compte ne voit pas un dépôt en attente.
        assert_eq!(l.invoice_status(&inv, &account_id("autre")), None);
        assert_eq!(
            l.credit_invoice(&inv, 100 * NANO).unwrap(),
            Some(100 * NANO)
        );
        assert_eq!(l.credit_invoice(&inv, 100 * NANO).unwrap(), None);
        assert_eq!(l.balance(&id), Some((100 * NANO, 100 * NANO)));
        assert!(l.pending_invoices("ethereum:usdc").is_empty());
        assert_eq!(l.invoice_status(&inv, &id), Some(InvoiceStatus::Credited));
        // La moitié part à la conversion.
        assert_eq!(l.counter(TO_CONVERT), 50 * NANO);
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
        assert_eq!(l.counter(TO_CONVERT), 55 * NANO);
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
