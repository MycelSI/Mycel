//! Nœuds en mode WebRTC : pour les mineurs qui ne peuvent pas recevoir de connexions (box sans
//! adresse publique, double NAT, VPN). Le nœud sort vers Mycel et attend ; le navigateur
//! passe par Mycel pour lui envoyer son offre WebRTC ; ensuite les deux se parlent directement
//! (le trafic ne passe pas par Mycel).
//!
//! - [`stun`] : petit serveur STUN (UDP 3478) pour que le navigateur et le nœud découvrent leur
//!   adresse publique sans serveur tiers (les serveurs STUN publics verraient l'IP des
//!   utilisateurs).
//! - [`Broker`] : mise en relation. Le nœud attend une offre (`poll`, attente longue), le
//!   navigateur envoie la sienne (`offer`) et attend la réponse du nœud (`answer`).
//!
//! Le nœud s'authentifie par un secret dont seule l'empreinte (SHA-256) est enregistrée.

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use tokio::sync::{Notify, oneshot};

/// Attente longue d'un nœud.
pub const POLL_WAIT: Duration = Duration::from_secs(25);
/// Attente de la réponse d'un nœud à une offre.
pub const ANSWER_WAIT: Duration = Duration::from_secs(15);
/// Un nœud est « présent » s'il a demandé du travail depuis moins que ceci.
pub const PRESENT_FOR: Duration = Duration::from_secs(60);
/// Nœuds suivis en mémoire au plus (présents ou partis depuis moins d'une heure).
const MAX_SLOTS: usize = 50_000;
/// Taille maximale d'une offre ou d'une réponse (SDP).
pub const MAX_SDP: usize = 16 * 1024;

/// Présent ?, adresse vue, compteurs annoncés (connexions, octets).
pub type Presence = (bool, Option<String>, Option<(i64, i64)>);

pub fn secret_hash(secret: &str) -> String {
    hex::encode(Sha256::digest(secret.as_bytes()))
}

struct Slot {
    secret_hash: String,
    last_poll: Instant,
    /// Adresse vue par Caddy (une seule part de récompense par adresse).
    ip: Option<String>,
    /// Compteurs annoncés par le nœud à sa dernière demande.
    counters: Option<(i64, i64)>,
    offers: VecDeque<(u64, String)>,
    notify: Arc<Notify>,
}

#[derive(Default)]
pub struct Broker {
    slots: Mutex<HashMap<String, Slot>>,
    answers: Mutex<HashMap<u64, (String, oneshot::Sender<String>)>>,
    next_id: Mutex<u64>,
}

pub enum PollResult {
    Offer(u64, String),
    Nothing,
    /// Le secret ne correspond pas à celui déjà vu pour ce nœud.
    Refused,
}

impl Broker {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Le nœud demande du travail : il est marqué présent, et reçoit une offre si une arrive
    /// avant [`POLL_WAIT`]. `registered_hash` : empreinte enregistrée pour ce nœud, s'il l'est.
    pub async fn poll(
        &self,
        node: &str,
        secret: &str,
        registered_hash: Option<String>,
        ip: Option<String>,
        counters: Option<(i64, i64)>,
    ) -> PollResult {
        let hash = secret_hash(secret);
        let notify = {
            let Ok(mut slots) = self.slots.lock() else {
                return PollResult::Nothing;
            };
            // Un nœud enregistré ne répond qu'à son secret ; un nœud pas encore enregistré
            // garde le premier secret vu (tant qu'il reste présent).
            let expected = registered_hash.or_else(|| {
                slots
                    .get(node)
                    .filter(|s| s.last_poll.elapsed() < PRESENT_FOR)
                    .map(|s| s.secret_hash.clone())
            });
            if expected.is_some_and(|h| h != hash) {
                return PollResult::Refused;
            }
            // Mémoire bornée : au-delà, seuls les nœuds déjà suivis sont servis.
            if !slots.contains_key(node) && slots.len() >= MAX_SLOTS {
                return PollResult::Refused;
            }
            let slot = slots.entry(node.to_string()).or_insert_with(|| Slot {
                secret_hash: hash.clone(),
                last_poll: Instant::now(),
                ip: None,
                counters: None,
                offers: VecDeque::new(),
                notify: Arc::new(Notify::new()),
            });
            slot.secret_hash = hash;
            slot.last_poll = Instant::now();
            slot.ip = ip.or(slot.ip.take());
            slot.counters = counters.or(slot.counters);
            if let Some((id, offer)) = slot.offers.pop_front() {
                return PollResult::Offer(id, offer);
            }
            slot.notify.clone()
        };
        let _ = tokio::time::timeout(POLL_WAIT, notify.notified()).await;
        let Ok(mut slots) = self.slots.lock() else {
            return PollResult::Nothing;
        };
        match slots.get_mut(node) {
            Some(slot) => {
                slot.last_poll = Instant::now();
                match slot.offers.pop_front() {
                    Some((id, offer)) => PollResult::Offer(id, offer),
                    None => PollResult::Nothing,
                }
            }
            None => PollResult::Nothing,
        }
    }

    /// Le navigateur envoie son offre à l'un de `candidates` (nœuds enregistrés présents) et
    /// attend sa réponse.
    pub async fn offer(&self, candidates: &[String], offer: String) -> Option<String> {
        let (id, rx) = {
            let mut next = self.next_id.lock().ok()?;
            *next += 1;
            let id = *next;
            let (tx, rx) = oneshot::channel();
            let mut slots = self.slots.lock().ok()?;
            let present: Vec<&String> = candidates
                .iter()
                .filter(|n| {
                    slots
                        .get(*n)
                        .is_some_and(|s| s.last_poll.elapsed() < PRESENT_FOR)
                })
                .collect();
            if present.is_empty() {
                return None;
            }
            let mut pick = [0u8; 8];
            let _ = getrandom::fill(&mut pick);
            let node = present[u64::from_le_bytes(pick) as usize % present.len()].clone();
            let slot = slots.get_mut(&node)?;
            slot.offers.push_back((id, offer));
            slot.notify.notify_one();
            self.answers.lock().ok()?.insert(id, (node, tx));
            (id, rx)
        };
        let answer = tokio::time::timeout(ANSWER_WAIT, rx).await.ok()?.ok();
        if let Ok(mut answers) = self.answers.lock() {
            answers.remove(&id);
        }
        // Offre pas encore prise par le nœud : retirée.
        if answer.is_none()
            && let Ok(mut slots) = self.slots.lock()
        {
            for slot in slots.values_mut() {
                slot.offers.retain(|(i, _)| *i != id);
            }
        }
        answer
    }

    /// Réponse du nœud à l'offre `id` (le nœud doit être celui qui l'a reçue).
    pub fn answer(&self, node: &str, secret: &str, id: u64, answer: String) -> bool {
        let hash = secret_hash(secret);
        let ok_secret = self
            .slots
            .lock()
            .ok()
            .and_then(|s| s.get(node).map(|s| s.secret_hash == hash))
            .unwrap_or(false);
        if !ok_secret {
            return false;
        }
        let Some((owner, tx)) = self.answers.lock().ok().and_then(|mut a| a.remove(&id)) else {
            return false;
        };
        if owner != node {
            return false;
        }
        tx.send(answer).is_ok()
    }

    /// Présent avec ce secret (enregistrement d'un nœud WebRTC).
    pub fn present_with(&self, node: &str, hash: &str) -> bool {
        self.slots.lock().ok().is_some_and(|s| {
            s.get(node)
                .is_some_and(|s| s.secret_hash == hash && s.last_poll.elapsed() < PRESENT_FOR)
        })
    }

    /// Présence, adresse et compteurs d'un nœud (sondes et récompenses).
    pub fn presence(&self, node: &str) -> Option<Presence> {
        let slots = self.slots.lock().ok()?;
        let s = slots.get(node)?;
        Some((
            s.last_poll.elapsed() < PRESENT_FOR,
            s.ip.clone(),
            s.counters,
        ))
    }

    /// Nœuds présents (pour l'application : y a-t-il des nœuds WebRTC ?).
    pub fn present_nodes(&self) -> Vec<String> {
        self.slots
            .lock()
            .map(|s| {
                s.iter()
                    .filter(|(_, v)| v.last_poll.elapsed() < PRESENT_FOR)
                    .map(|(k, _)| k.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Oubli des nœuds partis depuis longtemps.
    pub fn prune(&self) {
        if let Ok(mut slots) = self.slots.lock() {
            slots.retain(|_, s| s.last_poll.elapsed() < Duration::from_secs(3600));
        }
    }
}

/// Serveur STUN minimal (RFC 5389) : répond aux « Binding Request » par l'adresse vue
/// (XOR-MAPPED-ADDRESS). Rien n'est noté.
pub mod stun {
    use super::*;

    const MAGIC: u32 = 0x2112_A442;

    pub fn response(request: &[u8], from: SocketAddr) -> Option<Vec<u8>> {
        if request.len() < 20 || request[0] & 0xc0 != 0 {
            return None;
        }
        let kind = u16::from_be_bytes([request[0], request[1]]);
        let cookie = u32::from_be_bytes([request[4], request[5], request[6], request[7]]);
        if kind != 0x0001 || cookie != MAGIC {
            return None;
        }
        let tid = &request[8..20];
        let mut attr = Vec::new();
        let port = from.port() ^ (MAGIC >> 16) as u16;
        match from.ip() {
            std::net::IpAddr::V4(v4) => {
                attr.extend_from_slice(&[0x00, 0x01]);
                attr.extend_from_slice(&port.to_be_bytes());
                let ip = u32::from(v4) ^ MAGIC;
                attr.extend_from_slice(&ip.to_be_bytes());
            }
            std::net::IpAddr::V6(v6) => {
                attr.extend_from_slice(&[0x00, 0x02]);
                attr.extend_from_slice(&port.to_be_bytes());
                let mut key = [0u8; 16];
                key[..4].copy_from_slice(&MAGIC.to_be_bytes());
                key[4..].copy_from_slice(tid);
                let ip: Vec<u8> = v6.octets().iter().zip(key).map(|(a, b)| a ^ b).collect();
                attr.extend_from_slice(&ip);
            }
        }
        let mut out = Vec::with_capacity(32 + attr.len());
        out.extend_from_slice(&0x0101u16.to_be_bytes());
        out.extend_from_slice(&((4 + attr.len()) as u16).to_be_bytes());
        out.extend_from_slice(&MAGIC.to_be_bytes());
        out.extend_from_slice(tid);
        out.extend_from_slice(&0x0020u16.to_be_bytes()); // XOR-MAPPED-ADDRESS
        out.extend_from_slice(&(attr.len() as u16).to_be_bytes());
        out.extend_from_slice(&attr);
        Some(out)
    }

    /// Écoute en UDP et répond, sans fin.
    pub async fn serve(addr: SocketAddr) {
        let socket = match tokio::net::UdpSocket::bind(addr).await {
            Ok(s) => s,
            Err(e) => {
                eprintln!("STUN ({addr}) : {e}");
                return;
            }
        };
        let mut buf = [0u8; 1500];
        loop {
            let Ok((n, from)) = socket.recv_from(&mut buf).await else {
                continue;
            };
            if let Some(resp) = response(&buf[..n], from) {
                let _ = socket.send_to(&resp, from).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stun_answers_with_the_xored_address() {
        let mut req = vec![0x00, 0x01, 0x00, 0x00, 0x21, 0x12, 0xA4, 0x42];
        req.extend_from_slice(&[7u8; 12]);
        let from: SocketAddr = "203.0.113.5:40000".parse().unwrap();
        let resp = stun::response(&req, from).unwrap();
        assert_eq!(&resp[..2], &[0x01, 0x01]);
        assert_eq!(&resp[8..20], &[7u8; 12]);
        // Attribut XOR-MAPPED-ADDRESS : port et adresse « xorés » avec le cookie.
        let attr = &resp[20..];
        assert_eq!(&attr[..2], &[0x00, 0x20]);
        let port = u16::from_be_bytes([attr[6], attr[7]]) ^ 0x2112;
        let ip = u32::from_be_bytes([attr[8], attr[9], attr[10], attr[11]]) ^ 0x2112_A442;
        assert_eq!(port, 40000);
        assert_eq!(std::net::Ipv4Addr::from(ip).to_string(), "203.0.113.5");
        // Pas une requête STUN : pas de réponse.
        assert!(stun::response(&[0u8; 10], from).is_none());
    }

    #[tokio::test]
    async fn an_offer_reaches_a_present_node_and_its_answer_comes_back() {
        let b = Broker::new();
        let node = "N1".to_string();
        // Le nœud attend du travail.
        let poller = {
            let b = b.clone();
            tokio::spawn(async move { b.poll("N1", "secret", None, None, None).await })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        let client = {
            let b = b.clone();
            let node = node.clone();
            tokio::spawn(async move { b.offer(&[node], "OFFER".into()).await })
        };
        let PollResult::Offer(id, offer) = poller.await.unwrap() else {
            panic!("no offer")
        };
        assert_eq!(offer, "OFFER");
        // Mauvais secret : refusé.
        assert!(!b.answer("N1", "wrong", id, "X".into()));
        assert!(b.answer("N1", "secret", id, "ANSWER".into()));
        assert_eq!(client.await.unwrap().as_deref(), Some("ANSWER"));
        // Un autre secret pour le même nœud présent : refusé.
        assert!(matches!(
            b.poll("N1", "other", None, None, None).await,
            PollResult::Refused
        ));
        assert!(b.present_with("N1", &secret_hash("secret")));
    }

    #[tokio::test]
    async fn no_present_node_means_no_answer() {
        let b = Broker::new();
        assert!(b.offer(&["absent".into()], "OFFER".into()).await.is_none());
    }
}
