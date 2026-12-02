//! Carte du réseau Tor pour l'application web : consensus, microdescripteurs et certificats des
//! autorités, servis en Brotli sous `/mycel/tor/…`.
//!
//! L'application joint Mycel à travers Tor (webtor, dans la page). Il lui faut la liste des
//! relais avant d'ouvrir son premier circuit : la passerelle la lui sert, et la tient à jour.
//! Elle ne peut pas tricher : le navigateur exige un consensus signé par la majorité des
//! autorités Tor, des microdescripteurs dont l'empreinte figure dans ce consensus, et la
//! quasi-totalité des relais utilisables (sinon la passerelle choisirait les chemins).
//!
//! Pour ménager les autorités : consensus compressé toutes les 30 min, seulement les
//! microdescripteurs nouveaux, certificats toutes les 6 h.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use base64::Engine;
use sha2::{Digest, Sha256};
use tokio::sync::RwLock;

/// Ports d'annuaire des autorités Tor (comme `scripts/fetch-consensus.sh` de webtor-rs).
const AUTHORITIES: &[&str] = &[
    "193.23.244.244:80", // dannenberg
    "131.188.40.189:80", // gabelmoo
    "204.13.164.118:80", // bastet
    "199.58.81.140:80",  // longclaw
    "171.25.193.9:443",  // maatuska
    "86.59.21.38:80",    // tor26
];
const REFRESH_EVERY: Duration = Duration::from_secs(30 * 60);
const CERTS_EVERY: Duration = Duration::from_secs(6 * 3600);
/// Microdescripteurs demandés par requête (longueur d'URL raisonnable).
const BATCH: usize = 90;
/// Demandes simultanées au premier chargement (environ 105 lots).
const PARALLEL: usize = 4;

/// Fichiers servis, déjà compressés.
#[derive(Default)]
pub struct Files {
    pub consensus: Option<Bytes>,
    pub microdescriptors: Option<Bytes>,
    pub certs: Option<Bytes>,
}

#[derive(Default)]
pub struct TorDir {
    pub files: RwLock<Files>,
}

/// Contenu d'un document d'annuaire, décompressé (`.z` : zlib).
async fn fetch(http: &reqwest::Client, path: &str) -> Option<String> {
    let start = rand_index(AUTHORITIES.len());
    for i in 0..AUTHORITIES.len() {
        let auth = AUTHORITIES[(start + i) % AUTHORITIES.len()];
        let url = format!("http://{auth}{path}.z");
        let Ok(resp) = http.get(&url).timeout(Duration::from_secs(90)).send().await else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        let Ok(bytes) = resp.bytes().await else {
            continue;
        };
        let mut text = String::new();
        if flate2::read::ZlibDecoder::new(&bytes[..])
            .read_to_string(&mut text)
            .is_ok()
            && !text.is_empty()
        {
            return Some(text);
        }
    }
    None
}

fn rand_index(n: usize) -> usize {
    let mut b = [0u8; 8];
    let _ = getrandom::fill(&mut b);
    (u64::from_le_bytes(b) % n as u64) as usize
}

fn brotli(text: &str) -> Bytes {
    let mut out = Vec::new();
    {
        let mut w = brotli::CompressorWriter::new(&mut out, 1 << 16, 9, 22);
        let _ = w.write_all(text.as_bytes());
    }
    Bytes::from(out)
}

/// Empreintes (`m`) des relais Fast du consensus, dans l'ordre.
fn fast_digests(consensus: &str) -> Vec<String> {
    let mut out = Vec::new();
    let (mut digest, mut fast, mut in_relay) = (None::<String>, false, false);
    let mut flush = |digest: &mut Option<String>, fast: bool| {
        if let Some(d) = digest.take()
            && fast
        {
            out.push(d);
        }
    };
    for line in consensus.lines() {
        if line.starts_with("r ") {
            if in_relay {
                flush(&mut digest, fast);
            }
            in_relay = true;
            fast = false;
        } else if in_relay && let Some(m) = line.strip_prefix("m ") {
            digest = Some(m.split(',').next().unwrap_or("").trim().to_string());
        } else if in_relay && line.starts_with("s ") {
            fast = line.split(' ').any(|f| f == "Fast");
        } else if line.starts_with("directory-footer") {
            break;
        }
    }
    if in_relay {
        flush(&mut digest, fast);
    }
    out
}

/// Découpe une réponse en microdescripteurs (chacun commence par `onion-key`), indexés par
/// leur empreinte : base64 sans remplissage du SHA-256 du texte.
fn split_microdescs(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut starts: Vec<usize> = text
        .match_indices("onion-key\n")
        .filter(|(i, _)| *i == 0 || text.as_bytes()[i - 1] == b'\n')
        .map(|(i, _)| i)
        .collect();
    starts.push(text.len());
    for w in starts.windows(2) {
        let md = &text[w[0]..w[1]];
        let digest = base64::engine::general_purpose::STANDARD_NO_PAD.encode(Sha256::digest(md));
        out.push((digest, md.to_string()));
    }
    out
}

/// Âge maximal d'une carte enregistrée reprise au démarrage (le navigateur refuse un consensus
/// plus de 6 h après sa fin de validité, qui suit sa publication de 3 h).
const SAVED_MAX_AGE: Duration = Duration::from_secs(6 * 3600);
/// Les certificats des autorités valent des mois : ils ne sont re-téléchargés que rarement.
const CERTS_MAX_AGE: Duration = Duration::from_secs(30 * 24 * 3600);
const NAMES: [&str; 3] = [
    "consensus.txt.br",
    "microdescriptors.txt.br",
    "authority-certs.txt.br",
];

/// Reprend la dernière carte enregistrée : servie tout de suite après un redémarrage, au lieu
/// de quelques minutes d'attente (l'application ne pouvait pas ouvrir Tor pendant ce temps).
fn load_saved(store: &std::path::Path) -> Option<Files> {
    let read = |name: &str, max_age: Duration| -> Option<Bytes> {
        let path = store.join(name);
        let age = std::fs::metadata(&path)
            .ok()?
            .modified()
            .ok()?
            .elapsed()
            .ok()?;
        (age < max_age).then(|| std::fs::read(&path).ok().map(Bytes::from))?
    };
    Some(Files {
        consensus: Some(read(NAMES[0], SAVED_MAX_AGE)?),
        microdescriptors: Some(read(NAMES[1], SAVED_MAX_AGE)?),
        certs: Some(read(NAMES[2], CERTS_MAX_AGE)?),
    })
}

/// Enregistre un fichier (écrit à côté puis renommé : jamais à moitié écrit).
fn save(store: &std::path::Path, name: &str, data: &Bytes) {
    let tmp = store.join(format!("{name}.tmp"));
    if std::fs::create_dir_all(store).is_ok() && std::fs::write(&tmp, data).is_ok() {
        let _ = std::fs::rename(&tmp, store.join(name));
    }
}

/// Tâche de fond : tient la carte à jour, et l'enregistre dans `store`.
pub async fn keep_fresh(
    dir: std::sync::Arc<TorDir>,
    http: reqwest::Client,
    store: std::path::PathBuf,
) {
    if let Some(saved) = load_saved(&store) {
        *dir.files.write().await = saved;
    }
    let mut mds: HashMap<String, String> = HashMap::new();
    let mut certs_at: Option<Instant> = None;
    loop {
        if certs_at.is_none_or(|t| t.elapsed() >= CERTS_EVERY)
            && let Some(certs) = fetch(&http, "/tor/keys/all").await
        {
            let certs = brotli(&certs);
            save(&store, NAMES[2], &certs);
            dir.files.write().await.certs = Some(certs);
            certs_at = Some(Instant::now());
        }
        if let Some(consensus) = fetch(&http, "/tor/status-vote/current/consensus-microdesc").await
        {
            let wanted = fast_digests(&consensus);
            let missing: Vec<&String> = wanted.iter().filter(|d| !mds.contains_key(*d)).collect();
            // Quelques demandes à la fois, chacune chez une autorité tirée au hasard.
            use futures_util::StreamExt;
            let paths: Vec<String> = missing
                .chunks(BATCH)
                .map(|batch| {
                    format!(
                        "/tor/micro/d/{}",
                        batch
                            .iter()
                            .map(|d| d.as_str())
                            .collect::<Vec<_>>()
                            .join("-")
                    )
                })
                .collect();
            let texts: Vec<Option<String>> = futures_util::stream::iter(paths)
                .map(|path| {
                    let http = http.clone();
                    async move { fetch(&http, &path).await }
                })
                .buffer_unordered(PARALLEL)
                .collect()
                .await;
            for text in texts.into_iter().flatten() {
                mds.extend(split_microdescs(&text));
            }
            let keep: std::collections::HashSet<&String> = wanted.iter().collect();
            mds.retain(|d, _| keep.contains(d));
            let body: String = wanted
                .iter()
                .filter_map(|d| mds.get(d))
                .map(String::as_str)
                .collect();
            let (consensus, body) = (brotli(&consensus), brotli(&body));
            save(&store, NAMES[0], &consensus);
            save(&store, NAMES[1], &body);
            let mut files = dir.files.write().await;
            files.consensus = Some(consensus);
            files.microdescriptors = Some(body);
        }
        tokio::time::sleep(REFRESH_EVERY).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_fast_relays() {
        let c = "network-status-version 3 microdesc\n\
                 r A x 2026 1.2.3.4 9001 0\nm AAA\ns Fast Running Valid\n\
                 r B x 2026 1.2.3.5 9001 0\nm BBB\ns Running Valid\n\
                 r C x 2026 1.2.3.6 9001 0\ns Exit Fast\nm CCC\n\
                 directory-footer\n";
        assert_eq!(fast_digests(c), vec!["AAA", "CCC"]);
    }

    #[test]
    fn microdesc_digest_is_sha256_of_its_text() {
        let text = "onion-key\nntor-onion-key abc=\nid ed25519 x\nonion-key\nntor-onion-key def=\n";
        let mds = split_microdescs(text);
        assert_eq!(mds.len(), 2);
        assert_eq!(mds[0].1, "onion-key\nntor-onion-key abc=\nid ed25519 x\n");
        let expected = base64::engine::general_purpose::STANDARD_NO_PAD.encode(Sha256::digest(
            b"onion-key\nntor-onion-key abc=\nid ed25519 x\n",
        ));
        assert_eq!(mds[0].0, expected);
    }
}
