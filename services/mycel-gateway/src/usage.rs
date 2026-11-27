//! Comptage de l'usage sans rien lire du contenu.
//!
//! En streaming E2EE, Chutes envoie un événement SSE `{"e2e": …}` par morceau chiffré. Mesuré
//! en novembre 2026 sur Qwen3.6, Gemma 4 et Kimi K2.6 : **2 morceaux par jeton de sortie**, plus
//! 4 à 6 morceaux fixes. La passerelle compte donc les morceaux au passage pour estimer les
//! jetons de sortie. Le client ne peut pas tricher : c'est l'enclave qui produit les morceaux.
//!
//! Les jetons d'entrée ne sont pas visibles (la requête est compressée puis chiffrée) : on garde
//! seulement la taille des requêtes, en attendant mieux.
//!
//! La référence de Chutes prévoit aussi un événement `{"usage": …}` en clair. S'il apparaît, il
//! est exact et remplace l'estimation.
//!
//! Rien n'est journalisé par requête : on ne garde que des totaux en mémoire.

use std::sync::{Arc, Mutex};

use serde::Serialize;

/// Lignes plus longues ignorées pour l'événement d'usage : ce sont des morceaux chiffrés.
const MAX_USAGE_LINE: usize = 4096;
const USAGE_PREFIX: &[u8] = b"data: {\"usage\"";
const CHUNK_PREFIX: &[u8] = b"data: {\"e2e\":";
/// Morceaux par jeton de sortie, mesuré.
const CHUNKS_PER_TOKEN: u64 = 2;

/// Totaux d'un jeton d'accès.
#[derive(Clone, Copy, Default, Serialize)]
pub struct Totals {
    pub requests: u64,
    /// Jetons de sortie : exacts si Chutes envoie l'usage en clair, sinon estimés.
    pub completion_tokens: u64,
    /// Jetons d'entrée : seulement quand l'usage exact est disponible.
    pub prompt_tokens: u64,
    /// Taille totale des requêtes chiffrées, en octets (indice pour les jetons d'entrée).
    pub request_bytes: u64,
    /// Requêtes dont l'usage est estimé (pas d'événement d'usage en clair).
    pub estimated: u64,
}

/// Totaux de tous les jetons d'accès, indexés comme la configuration.
pub type Ledger = Arc<Mutex<Vec<Totals>>>;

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

/// Observe un flux SSE au passage. À sa destruction (fin du flux ou client parti), il ajoute
/// l'usage relevé aux totaux du jeton.
pub struct Tap {
    ledger: Ledger,
    token: usize,
    request_bytes: u64,
    line: Vec<u8>,
    state: Line,
    chunks: u64,
    usage: Option<Usage>,
}

impl Tap {
    pub fn new(ledger: Ledger, token: usize, request_bytes: usize) -> Self {
        Self {
            ledger,
            token,
            request_bytes: request_bytes as u64,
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
        let estimate = self.estimated_completion_tokens();
        let Ok(mut ledger) = self.ledger.lock() else {
            return;
        };
        let Some(t) = ledger.get_mut(self.token) else {
            return;
        };
        t.requests += 1;
        t.request_bytes += self.request_bytes;
        match self.usage {
            Some(u) => {
                t.prompt_tokens += u.prompt_tokens;
                t.completion_tokens += u.completion_tokens;
            }
            None => {
                t.completion_tokens += estimate;
                t.estimated += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ledger() -> Ledger {
        Arc::new(Mutex::new(vec![Totals::default(); 2]))
    }

    fn chunk(n: usize) -> String {
        format!("data: {{\"e2e\":\"{}\"}}\n\n", "A".repeat(n))
    }

    #[test]
    fn counts_chunks_across_boundaries_and_estimates_tokens() {
        let l = ledger();
        let mut stream = format!("data: {{\"e2e_init\":\"{}\"}}\n\n", "K".repeat(1450));
        for i in 0..378 {
            stream.push_str(&chunk(20 + i % 40));
        }
        let mut tap = Tap::new(l.clone(), 1, 3000);
        for piece in stream.as_bytes().chunks(7) {
            tap.feed(piece);
        }
        // Mesuré : 378 morceaux pour 187 jetons de sortie. L'estimation arrondit en notre faveur.
        assert_eq!(tap.estimated_completion_tokens(), 189);
        assert_eq!(tap.usage(), None);
        drop(tap);
        let t = l.lock().unwrap()[1];
        assert_eq!(
            (
                t.requests,
                t.completion_tokens,
                t.request_bytes,
                t.estimated
            ),
            (1, 189, 3000, 1)
        );
    }

    #[test]
    fn plaintext_usage_wins_over_estimate() {
        let l = ledger();
        let stream = format!(
            "{}{}data: {{\"usage\": {{\"prompt_tokens\": 23, \"completion_tokens\": 476}}}}\r\n\ndata: [DONE]\n\n",
            chunk(30),
            chunk(30)
        );
        let mut tap = Tap::new(l.clone(), 0, 100);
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
        let t = l.lock().unwrap()[0];
        assert_eq!(
            (t.prompt_tokens, t.completion_tokens, t.estimated),
            (23, 476, 0)
        );
    }

    #[test]
    fn usage_inside_other_line_is_not_trusted() {
        let l = ledger();
        let mut tap = Tap::new(l, 0, 0);
        tap.feed(b"data: {\"e2e_init\":\"x\", \"usage\": {\"prompt_tokens\": 1, \"completion_tokens\": 1}}\n");
        assert_eq!(tap.usage(), None);
        assert_eq!(tap.estimated_completion_tokens(), 0);
    }
}
