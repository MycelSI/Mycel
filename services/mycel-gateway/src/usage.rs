//! Comptage de l'usage sans rien lire du contenu.
//!
//! **Jetons de sortie.** En streaming E2EE, Chutes envoie un événement SSE `{"e2e": …}` par
//! morceau chiffré. Mesuré en novembre 2026 sur Qwen3.6, Gemma 4 et Kimi K2.6 : 2 morceaux par
//! jeton de sortie, plus 4 à 6 morceaux fixes. La passerelle compte les morceaux au passage.
//! Le client ne peut pas tricher : c'est l'enclave qui les produit.
//!
//! **Jetons d'entrée.** La requête est compressée (gzip) puis chiffrée : on n'en voit que la
//! taille. Mesuré : environ 2,5 Ko fixes (clés), puis 1,5 à 1,7 octet par jeton pour du texte
//! courant. On estime avec 1,4 octet par jeton (légèrement en notre faveur), multiplié par un
//! facteur de correction par modèle, recalé chaque heure sur les vrais chiffres de Chutes
//! (voir [`crate::reconcile`]).
//!
//! La référence de Chutes prévoit aussi un événement `{"usage": …}` en clair. S'il apparaît, il
//! est exact et remplace les estimations.
//!
//! Le même observateur débite le compte (voir [`crate::billing`]) : il étend la réserve au fil
//! du flux, et signale quand le solde est épuisé pour que la passerelle coupe la réponse.
//!
//! Rien n'est journalisé par requête. On garde seulement :
//! - des totaux par compte, en mémoire ;
//! - des cumuls par heure et par modèle, **tous utilisateurs confondus**, pour le rapprochement.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};

use serde::Serialize;

use crate::billing::{self, AccountId, Ledger, Price};

/// Lignes plus longues ignorées pour l'événement d'usage : ce sont des morceaux chiffrés.
const MAX_USAGE_LINE: usize = 4096;
const USAGE_PREFIX: &[u8] = b"data: {\"usage\"";
const CHUNK_PREFIX: &[u8] = b"data: {\"e2e\":";
/// Morceaux par jeton de sortie, mesuré.
const CHUNKS_PER_TOKEN: u64 = 2;
/// Partie fixe d'une requête chiffrée : chiffré ML-KEM, nonce, tag, clé de réponse, en-tête gzip.
pub const INPUT_OVERHEAD_BYTES: u64 = 2480;
/// Octets compressés par jeton d'entrée, pour l'estimation (mesuré : 1,5 à 1,7).
pub const BYTES_PER_INPUT_TOKEN: f64 = 1.4;
/// Heures de cumuls gardées pour le rapprochement.
const HOURLY_RETENTION: u64 = 72;
/// Rapports de rapprochement gardés.
const MAX_REPORTS: usize = 500;

/// Totaux d'un compte depuis le démarrage.
#[derive(Clone, Copy, Default, Serialize)]
pub struct Totals {
    pub requests: u64,
    /// Jetons d'entrée : exacts si Chutes envoie l'usage en clair, sinon estimés.
    pub prompt_tokens: u64,
    /// Jetons de sortie : exacts si Chutes envoie l'usage en clair, sinon estimés.
    pub completion_tokens: u64,
    /// Taille totale des requêtes chiffrées, en octets.
    pub request_bytes: u64,
    /// Requêtes dont l'usage est estimé.
    pub estimated: u64,
}

/// Cumul d'une heure pour un modèle, tous utilisateurs confondus.
#[derive(Clone, Copy, Default, Serialize)]
pub struct HourAgg {
    pub requests: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

/// Résultat du rapprochement d'une heure pour un modèle.
#[derive(Clone, Serialize)]
pub struct Report {
    /// Heure (secondes Unix du début de l'heure, UTC).
    pub hour_start: u64,
    pub chute_id: String,
    pub requests: (u64, u64),
    /// (estimé, réel)
    pub input_tokens: (u64, u64),
    /// (estimé, réel)
    pub output_tokens: (u64, u64),
    /// Facteur de correction des jetons d'entrée après ce rapprochement.
    pub input_factor_after: f64,
}

/// Compteurs partagés de la passerelle.
pub struct Meter {
    totals: Mutex<HashMap<AccountId, Totals>>,
    hourly: Mutex<HashMap<(String, u64), HourAgg>>,
    input_factor: Mutex<HashMap<String, f64>>,
    reconciled: Mutex<HashSet<(String, u64)>>,
    reports: Mutex<VecDeque<Report>>,
    /// Solde du compte Chutes au dernier relevé, en dollars.
    pub chutes_balance: Mutex<Option<f64>>,
}

impl Meter {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            totals: Mutex::new(HashMap::new()),
            hourly: Mutex::new(HashMap::new()),
            input_factor: Mutex::new(HashMap::new()),
            reconciled: Mutex::new(HashSet::new()),
            reports: Mutex::new(VecDeque::new()),
            chutes_balance: Mutex::new(None),
        })
    }

    pub fn totals(&self, account: &AccountId) -> Totals {
        self.totals
            .lock()
            .ok()
            .and_then(|l| l.get(account).copied())
            .unwrap_or_default()
    }

    pub fn input_factor(&self, chute_id: &str) -> f64 {
        self.input_factor
            .lock()
            .ok()
            .and_then(|f| f.get(chute_id).copied())
            .unwrap_or(1.0)
    }

    /// Jetons d'entrée estimés d'après la taille de la requête chiffrée, arrondis au supérieur.
    pub fn estimate_input(&self, chute_id: &str, request_bytes: usize) -> u64 {
        let text = (request_bytes as u64).saturating_sub(INPUT_OVERHEAD_BYTES) as f64;
        (text / BYTES_PER_INPUT_TOKEN * self.input_factor(chute_id)).ceil() as u64
    }

    fn record(&self, account: &AccountId, chute_id: &str, hour: u64, r: &Recorded) {
        if let Ok(mut l) = self.totals.lock() {
            let t = l.entry(*account).or_default();
            t.requests += 1;
            t.prompt_tokens += r.input;
            t.completion_tokens += r.output;
            t.request_bytes += r.request_bytes;
            t.estimated += u64::from(r.estimated);
        }
        if let Ok(mut h) = self.hourly.lock() {
            let agg = h.entry((chute_id.to_string(), hour)).or_default();
            agg.requests += 1;
            agg.input_tokens += r.input;
            agg.output_tokens += r.output;
            h.retain(|(_, hr), _| hr + HOURLY_RETENTION >= hour);
        }
    }

    /// Compare nos cumuls d'une heure aux chiffres réels de Chutes, et recale le facteur de
    /// correction des jetons d'entrée du modèle. Une heure n'est rapprochée qu'une fois.
    pub fn reconcile(&self, chute_id: &str, hour: u64, real: HourAgg) -> Option<Report> {
        let key = (chute_id.to_string(), hour);
        let ours = self.hourly.lock().ok()?.get(&key).copied()?;
        {
            let mut done = self.reconciled.lock().ok()?;
            if !done.insert(key) {
                return None;
            }
            // Les heures sorties de `hourly` ne seront plus rapprochées : inutile de s'en souvenir.
            done.retain(|(_, hr)| hr + HOURLY_RETENTION >= hour);
        }
        let mut factors = self.input_factor.lock().ok()?;
        let factor = factors.entry(chute_id.to_string()).or_insert(1.0);
        // On ne recale que si l'heure est complète des deux côtés : même nombre de requêtes.
        // Sinon (redémarrage en cours d'heure, clé Chutes utilisée ailleurs), l'écart ne dit
        // rien de notre estimation. Volume trop faible : pas assez fiable non plus.
        if ours.requests == real.requests && ours.input_tokens >= 2000 && real.input_tokens > 0 {
            let ratio = real.input_tokens as f64 / ours.input_tokens as f64;
            // Recalage progressif, borné.
            *factor = (*factor * (1.0 + 0.3 * (ratio - 1.0))).clamp(0.5, 5.0);
        }
        let report = Report {
            hour_start: hour * 3600,
            chute_id: chute_id.to_string(),
            requests: (ours.requests, real.requests),
            input_tokens: (ours.input_tokens, real.input_tokens),
            output_tokens: (ours.output_tokens, real.output_tokens),
            input_factor_after: *factor,
        };
        drop(factors);
        if let Ok(mut r) = self.reports.lock() {
            r.push_back(report.clone());
            while r.len() > MAX_REPORTS {
                r.pop_front();
            }
        }
        Some(report)
    }

    /// Instantané pour l'administration : facteurs, derniers rapprochements, solde Chutes.
    pub fn admin_snapshot(&self) -> serde_json::Value {
        let factors = self
            .input_factor
            .lock()
            .map(|f| f.clone())
            .unwrap_or_default();
        let reports: Vec<Report> = self
            .reports
            .lock()
            .map(|r| r.iter().rev().take(100).cloned().collect())
            .unwrap_or_default();
        let balance = self.chutes_balance.lock().ok().and_then(|b| *b);
        serde_json::json!({
            "chutes_balance_usd": balance,
            "input_factor": factors,
            "bytes_per_input_token": BYTES_PER_INPUT_TOKEN,
            "reports": reports,
        })
    }
}

/// Ce qui est ajouté aux compteurs à la fin d'un flux.
struct Recorded {
    input: u64,
    output: u64,
    request_bytes: u64,
    estimated: bool,
}

/// Usage exact, quand Chutes l'envoie en clair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
}

/// État de la ligne SSE en cours.
#[derive(PartialEq, Eq)]
enum Line {
    /// Début de ligne : on ne sait pas encore ce que c'est.
    Undecided,
    /// Morceau chiffré, déjà compté : on n'en garde rien.
    Chunk,
    /// Événement d'usage probable : on garde la ligne (bornée).
    MaybeUsage,
    /// Autre chose : ignoré.
    Other,
}

/// Heure courante (heures depuis l'époque Unix, UTC).
pub fn current_hour() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() / 3600)
        .unwrap_or(0)
}

/// Observe un flux SSE au passage. À sa destruction (fin du flux ou client parti), il ajoute
/// l'usage relevé aux compteurs.
/// Débit d'une requête : le compte, le prix du modèle et la réserve en cours.
pub struct Bill {
    pub ledger: Arc<Ledger>,
    pub account: AccountId,
    pub price: Price,
    /// Montant réservé sur le compte, en nano-dollars.
    pub held: i64,
}

pub struct Tap {
    meter: Arc<Meter>,
    bill: Bill,
    exhausted: bool,
    cancelled: bool,
    settled: bool,
    chute_id: String,
    hour: u64,
    request_bytes: u64,
    input_estimate: u64,
    line: Vec<u8>,
    state: Line,
    chunks: u64,
    usage: Option<Usage>,
}

impl Tap {
    pub fn new(meter: Arc<Meter>, bill: Bill, chute_id: &str, request_bytes: usize) -> Self {
        let input_estimate = meter.estimate_input(chute_id, request_bytes);
        Self {
            meter,
            bill,
            exhausted: false,
            cancelled: false,
            settled: false,
            chute_id: chute_id.to_string(),
            hour: current_hour(),
            request_bytes: request_bytes as u64,
            input_estimate,
            line: Vec::new(),
            state: Line::Undecided,
            chunks: 0,
            usage: None,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if b == b'\n' {
                if self.state == Line::MaybeUsage {
                    self.end_usage_line();
                }
                self.line.clear();
                self.state = Line::Undecided;
                continue;
            }
            match self.state {
                Line::Chunk | Line::Other => continue,
                Line::MaybeUsage => {
                    if self.line.len() < MAX_USAGE_LINE {
                        self.line.push(b);
                    } else {
                        self.state = Line::Other;
                        self.line.clear();
                    }
                    continue;
                }
                Line::Undecided => {}
            }
            self.line.push(b);
            let n = self.line.len();
            let is_prefix_of = |p: &[u8]| n <= p.len() && self.line[..] == p[..n];
            if is_prefix_of(CHUNK_PREFIX) {
                if n == CHUNK_PREFIX.len() {
                    self.chunks += 1;
                    self.state = Line::Chunk;
                    self.line.clear();
                    self.check_budget();
                }
            } else if is_prefix_of(USAGE_PREFIX) {
                if n == USAGE_PREFIX.len() {
                    self.state = Line::MaybeUsage;
                }
            } else {
                self.state = Line::Other;
                self.line.clear();
            }
        }
    }

    fn end_usage_line(&mut self) {
        let line = self.line.strip_suffix(b"\r").unwrap_or(&self.line);
        let Some(json) = line.strip_prefix(b"data: ") else {
            return;
        };
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(json) else {
            return;
        };
        let u = &v["usage"];
        if let (Some(p), Some(c)) = (u["prompt_tokens"].as_u64(), u["completion_tokens"].as_u64()) {
            self.usage = Some(Usage {
                prompt_tokens: p,
                completion_tokens: c,
            });
        }
    }

    /// Étend la réserve si le coût courant la dépasse ; sinon, le solde est épuisé.
    fn check_budget(&mut self) {
        let b = &mut self.bill;
        let cost = b
            .price
            .revenue(self.input_estimate, self.chunks.div_ceil(CHUNKS_PER_TOKEN));
        if cost <= b.held {
            return;
        }
        let want = b
            .price
            .revenue(0, billing::EXTEND_OUTPUT_TOKENS)
            .max(cost - b.held);
        b.held += b.ledger.extend(&b.account, want);
        if cost > b.held {
            self.exhausted = true;
        }
    }

    /// Abandon avant toute réponse de Chutes : la réserve est rendue, rien n'est compté.
    pub fn cancel(mut self) {
        self.cancelled = true;
    }

    /// Fin normale du flux : débite tout de suite et renvoie le solde restant (nano-dollars),
    /// pour l'annoncer au client avant de fermer la réponse.
    pub fn finish(mut self) -> Option<i64> {
        self.settle();
        self.bill.ledger.balance(&self.bill.account).map(|(b, _)| b)
    }

    /// Vrai quand le solde ne couvre plus la réponse : la passerelle doit couper le flux.
    pub fn exhausted(&self) -> bool {
        self.exhausted
    }

    /// Jetons de sortie estimés d'après les morceaux, arrondis au supérieur.
    pub fn estimated_completion_tokens(&self) -> u64 {
        self.chunks.div_ceil(CHUNKS_PER_TOKEN)
    }

    #[cfg(test)]
    pub fn usage(&self) -> Option<Usage> {
        self.usage
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        if self.cancelled {
            self.bill.ledger.release(&self.bill.account, self.bill.held);
            return;
        }
        self.settle();
    }
}

impl Tap {
    /// Ajoute l'usage aux compteurs et débite le compte. Une seule fois.
    fn settle(&mut self) {
        if std::mem::replace(&mut self.settled, true) {
            return;
        }
        let r = match self.usage {
            Some(u) => Recorded {
                input: u.prompt_tokens,
                output: u.completion_tokens,
                request_bytes: self.request_bytes,
                estimated: false,
            },
            None => Recorded {
                input: self.input_estimate,
                output: self.estimated_completion_tokens(),
                request_bytes: self.request_bytes,
                estimated: true,
            },
        };
        self.meter
            .record(&self.bill.account, &self.chute_id, self.hour, &r);
        let split = self.bill.price.split(r.input, r.output);
        self.bill.ledger.settle(
            &self.bill.account,
            self.bill.held,
            split,
            billing::current_epoch(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::billing::NANO;

    const CHUTE: &str = "7aa5e899-c0ba-5482-af48-d3f31d635c9f";
    const ACCOUNT: AccountId = [7; 32];

    /// Compte crédité de `balance` nano-dollars, avec une réserve de `held`.
    fn bill(balance: i64, held: i64) -> Bill {
        let ledger = Ledger::in_memory();
        ledger.credit(&ACCOUNT, balance).unwrap();
        let held = ledger.hold(&ACCOUNT, 1, held).unwrap();
        Bill {
            ledger,
            account: ACCOUNT,
            // 0,25 / 2 $ par million (Qwen3.6) : ×2.
            price: Price::from_chutes(0.25, 2.0).unwrap(),
            held,
        }
    }

    fn chunk(n: usize) -> String {
        format!("data: {{\"e2e\":\"{}\"}}\n\n", "A".repeat(n))
    }

    #[test]
    fn counts_chunks_across_boundaries_and_estimates_tokens() {
        let m = Meter::new();
        let mut stream = format!("data: {{\"e2e_init\":\"{}\"}}\n\n", "K".repeat(1450));
        for i in 0..378 {
            stream.push_str(&chunk(20 + i % 40));
        }
        // Mesuré : 4286 octets pour 1181 jetons d'entrée (texte français).
        let b = bill(NANO, 100_000);
        let ledger = b.ledger.clone();
        let mut tap = Tap::new(m.clone(), b, CHUTE, 4286);
        for piece in stream.as_bytes().chunks(7) {
            tap.feed(piece);
        }
        // Mesuré : 378 morceaux pour 187 jetons de sortie. L'estimation arrondit en notre faveur.
        assert_eq!(tap.estimated_completion_tokens(), 189);
        assert_eq!(tap.usage(), None);
        drop(tap);
        let t = m.totals(&ACCOUNT);
        assert_eq!((t.requests, t.completion_tokens, t.estimated), (1, 189, 1));
        // (4286 - 2480) / 1.4 = 1290 : un peu au-dessus des 1181 réels.
        assert_eq!(t.prompt_tokens, 1290);
        // Débit : (1290 × 250 + 189 × 2000) × 2 = 1 401 000 nano-dollars, réserve rendue.
        assert_eq!(
            ledger.balance(&ACCOUNT),
            Some((NANO - 1_401_000, NANO - 1_401_000))
        );
        let e = ledger.epoch(billing::current_epoch()).unwrap();
        assert_eq!(
            (e.revenue, e.chutes, e.miners),
            (1_401_000, 700_500, 175_125)
        );
    }

    #[test]
    fn plaintext_usage_wins_over_estimate() {
        let m = Meter::new();
        let stream = format!(
            "{}{}data: {{\"usage\": {{\"prompt_tokens\": 23, \"completion_tokens\": 476}}}}\r\n\ndata: [DONE]\n\n",
            chunk(30),
            chunk(30)
        );
        let mut tap = Tap::new(m.clone(), bill(NANO, 10_000), CHUTE, 100);
        for piece in stream.as_bytes().chunks(5) {
            tap.feed(piece);
        }
        assert_eq!(
            tap.usage(),
            Some(Usage {
                prompt_tokens: 23,
                completion_tokens: 476
            })
        );
        drop(tap);
        let t = m.totals(&ACCOUNT);
        assert_eq!(
            (t.prompt_tokens, t.completion_tokens, t.estimated),
            (23, 476, 0)
        );
    }

    #[test]
    fn usage_inside_other_line_is_not_trusted() {
        let m = Meter::new();
        let mut tap = Tap::new(m, bill(NANO, 10_000), CHUTE, 0);
        tap.feed(b"data: {\"e2e_init\":\"x\", \"usage\": {\"prompt_tokens\": 1, \"completion_tokens\": 1}}\n");
        assert_eq!(tap.usage(), None);
        assert_eq!(tap.estimated_completion_tokens(), 0);
    }

    #[test]
    fn reconciliation_moves_input_factor_toward_reality() {
        let m = Meter::new();
        let hour = current_hour();
        // Nos estimations : 10 000 jetons d'entrée ; Chutes en a compté 20 000.
        m.record(
            &ACCOUNT,
            CHUTE,
            hour,
            &Recorded {
                input: 10_000,
                output: 500,
                request_bytes: 0,
                estimated: true,
            },
        );
        let real = HourAgg {
            requests: 1,
            input_tokens: 20_000,
            output_tokens: 498,
        };
        let r = m.reconcile(CHUTE, hour, real).unwrap();
        assert!((r.input_factor_after - 1.3).abs() < 1e-9);
        assert_eq!(r.input_tokens, (10_000, 20_000));
        // Une heure n'est rapprochée qu'une fois.
        assert!(m.reconcile(CHUTE, hour, real).is_none());
        // Les estimations suivantes tiennent compte du facteur.
        assert_eq!(m.estimate_input(CHUTE, 2480 + 140), 130);
    }

    #[test]
    fn incomplete_hours_do_not_move_the_factor() {
        let m = Meter::new();
        let hour = current_hour();
        m.record(
            &ACCOUNT,
            CHUTE,
            hour,
            &Recorded {
                input: 10_000,
                output: 500,
                request_bytes: 0,
                estimated: true,
            },
        );
        // Chutes a vu 3 requêtes, nous 1 : redémarrage ou clé utilisée ailleurs.
        let r = m
            .reconcile(
                CHUTE,
                hour,
                HourAgg {
                    requests: 3,
                    input_tokens: 30_000,
                    output_tokens: 1500,
                },
            )
            .unwrap();
        assert_eq!(r.input_factor_after, 1.0);
    }

    #[test]
    fn small_hours_do_not_move_the_factor() {
        let m = Meter::new();
        let hour = current_hour();
        m.record(
            &ACCOUNT,
            CHUTE,
            hour,
            &Recorded {
                input: 100,
                output: 10,
                request_bytes: 0,
                estimated: true,
            },
        );
        let r = m
            .reconcile(
                CHUTE,
                hour,
                HourAgg {
                    requests: 1,
                    input_tokens: 5000,
                    output_tokens: 10,
                },
            )
            .unwrap();
        assert_eq!(r.input_factor_after, 1.0);
    }

    #[test]
    fn reserve_is_extended_then_stream_is_cut_when_balance_runs_out() {
        let m = Meter::new();
        // Sortie à 4000 nano-dollars par jeton (2 $ × 2). Solde : 10 jetons ; réserve : 2.
        let b = bill(40_000, 8_000);
        let ledger = b.ledger.clone();
        let mut tap = Tap::new(m, b, CHUTE, 0);
        // 4 jetons : la réserve est étendue, le flux continue.
        tap.feed(chunk(10).repeat(8).as_bytes());
        assert!(!tap.exhausted());
        // 11 jetons : plus que le solde.
        tap.feed(chunk(10).repeat(14).as_bytes());
        assert!(tap.exhausted());
        drop(tap);
        // Le débit est plafonné par ce qui a été relayé : 11 jetons, solde légèrement négatif
        // au plus d'un jeton, puis le compte est bloqué.
        let (balance, available) = ledger.balance(&ACCOUNT).unwrap();
        assert_eq!(balance, 40_000 - 11 * 4000);
        assert_eq!(available, balance);
        assert!(ledger.hold(&ACCOUNT, 1, 1).is_err());
    }
}
