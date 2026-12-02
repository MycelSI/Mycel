//! Vérification de l'attestation TEE d'une instance Chutes (Intel TDX + GPU NVIDIA).
//!
//! Référence : `chutesai/chutes-api`, `docs/tee-verification.md` et `api/server/util.py`.
//! Les vérifications, dans l'ordre :
//!
//! 1. Signature du quote TDX, chaînée jusqu'à la racine Intel (DCAP, crate `dcap-qvl`), avec un
//!    statut TCB `UpToDate`.
//! 2. Mode debug du TD désactivé (bit 0 de `td_attributes`).
//! 3. `report_data[0..32] == SHA256(nonce_hex ‖ e2e_pubkey_b64)` : l'attestation est fraîche
//!    (c'est notre nonce) et la clé de chiffrement a été générée dans ce TD.
//! 4. `report_data[32..64] == SHA256(SPKI DER du certificat)` : le certificat TLS est lié au TD.
//! 5. Signature RSA-PKCS1v15-SHA256 de `attested_body` par ce certificat : la réponse vient bien
//!    du détenteur de la clé attestée.
//! 6. GPU NVIDIA attestés par NRAS, avec la même liaison comme nonce (voir [`super::gpu`]).

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use rsa::pkcs1v15::{Signature, VerifyingKey};
use rsa::pkcs8::DecodePublicKey;
use rsa::signature::Verifier;
use sha2::{Digest, Sha256};

use crate::chutes::gpu::{self, GpuReport};
use crate::chutes::{Error, InstanceEvidence};

/// Statut TCB exigé, comme dans la documentation Chutes.
pub const REQUIRED_TCB_STATUS: &str = "UpToDate";

/// Résultat d'une attestation réussie.
#[derive(Debug, Clone)]
pub struct AttestationReport {
    pub instance_id: String,
    /// Statut TCB renvoyé par DCAP.
    pub tcb_status: String,
    pub advisory_ids: Vec<String>,
    /// Mesure du TD initial (hex).
    pub mr_td: String,
    /// Registres de mesure au démarrage (hex).
    pub rtmrs: [String; 4],
    /// Signature de `attested_body` vérifiée (absente sur les proxys d'attestation < 0.2.0).
    pub key_possession_verified: bool,
    /// GPU attestés par NVIDIA.
    pub gpus: Vec<GpuReport>,
    /// Configuration Chutes publiée dont les registres correspondent (logiciel officiel).
    /// Rempli par le client après la vérification matérielle.
    pub reference: Option<String>,
}

/// Valeur attendue dans la première moitié de `report_data`.
pub fn expected_binding(nonce_hex: &str, e2e_pubkey_b64: &str) -> [u8; 32] {
    Sha256::digest(format!("{nonce_hex}{e2e_pubkey_b64}").as_bytes()).into()
}

fn fail(msg: impl Into<String>) -> Error {
    Error::Attestation(msg.into())
}

/// Vérifie la preuve d'une instance. Échoue à la moindre vérification manquée.
pub async fn verify_instance(
    http: &reqwest::Client,
    nras_url: &str,
    nras_bearer: Option<&str>,
    evidence: &InstanceEvidence,
    nonce_hex: &str,
    e2e_pubkey_b64: &str,
) -> Result<AttestationReport, Error> {
    let quote = B64
        .decode(&evidence.quote)
        .map_err(|e| fail(format!("quote base64 invalide : {e}")))?;

    // 1. Signature DCAP et statut TCB.
    let now = web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_err(|_| fail("horloge locale avant 1970"))?
        .as_secs();
    // Collatéral joint par la passerelle : signé par Intel, il ne peut pas être falsifié. On
    // exige en plus qu'il soit récent, pour qu'une passerelle ne resserve pas d'anciennes
    // données encore valables (d'avant une révocation). Sinon, ou s'il ne passe pas, on le
    // demande nous-mêmes à Phala.
    let provided = evidence
        .collateral
        .as_ref()
        .and_then(|c| serde_json::from_value::<dcap_qvl::QuoteCollateralV3>(c.clone()).ok())
        .filter(|c| collateral_is_recent(c, now));
    let checked = match provided {
        Some(c) => dcap_qvl::verify::verify(&quote, &c, now).ok(),
        None => None,
    };
    let verified = match checked {
        Some(v) => v,
        None => {
            // `fetch_and_verify` lit l'heure avec `std::time`, qui plante dans le navigateur
            // (wasm32) : on récupère le collatéral puis on vérifie avec l'heure de `web_time`.
            let collateral =
                dcap_qvl::collateral::CollateralClient::with_default_http(dcap_qvl::PHALA_PCCS_URL)
                    .map_err(|e| fail(format!("client DCAP : {e:#}")))?
                    .fetch(&quote)
                    .await
                    .map_err(|e| fail(format!("collatéral DCAP indisponible : {e:#}")))?;
            dcap_qvl::verify::verify(&quote, &collateral, now)
                .map_err(|e| fail(format!("vérification DCAP du quote TDX échouée : {e:#}")))?
        }
    };

    if verified.status != REQUIRED_TCB_STATUS {
        return Err(fail(format!(
            "statut TCB « {} » (attendu « {REQUIRED_TCB_STATUS} »), avis : {:?}",
            verified.status, verified.advisory_ids
        )));
    }
    let td = verified
        .report
        .as_td10()
        .ok_or_else(|| fail("le quote n'est pas un quote TDX"))?;

    // 2. Mode debug.
    if td.td_attributes[0] & 1 != 0 {
        return Err(fail("le TD tourne en mode debug"));
    }

    // 3. Fraîcheur et clé de chiffrement. `report_data` provient du rapport signé.
    let expected = expected_binding(nonce_hex, e2e_pubkey_b64);
    if td.report_data[..32] != expected {
        return Err(fail(format!(
            "report_data ne lie pas notre nonce à la clé publique de l'instance \
             (trouvé {}, attendu {})",
            hex::encode(&td.report_data[..32]),
            hex::encode(expected)
        )));
    }

    // 4. Certificat TLS lié au TD.
    let cert_der = B64
        .decode(&evidence.certificate)
        .map_err(|e| fail(format!("certificat base64 invalide : {e}")))?;
    let (_, cert) = x509_parser::parse_x509_certificate(&cert_der)
        .map_err(|e| fail(format!("certificat X.509 invalide : {e}")))?;
    let spki = cert.public_key().raw;
    let spki_hash: [u8; 32] = Sha256::digest(spki).into();
    if td.report_data[32..] != spki_hash {
        return Err(fail(format!(
            "report_data ne lie pas le certificat TLS (trouvé {}, attendu {})",
            hex::encode(&td.report_data[32..]),
            hex::encode(spki_hash)
        )));
    }

    // 5. Possession de la clé attestée.
    let key_possession_verified = match (&evidence.signature, &evidence.attested_body) {
        (Some(sig), Some(body)) => {
            let sig = B64
                .decode(sig)
                .map_err(|e| fail(format!("signature base64 invalide : {e}")))?;
            let body = B64
                .decode(body)
                .map_err(|e| fail(format!("attested_body base64 invalide : {e}")))?;
            let pk = rsa::PublicKey::from_public_key_der(spki)
                .map_err(|e| fail(format!("clé publique du certificat non RSA : {e}")))?;
            let sig = Signature::try_from(sig.as_slice())
                .map_err(|e| fail(format!("signature RSA invalide : {e}")))?;
            VerifyingKey::<Sha256>::new(pk)
                .verify(&body, &sig)
                .map_err(|_| fail("signature de attested_body invalide"))?;
            true
        }
        _ => false,
    };

    // 6. GPU NVIDIA, liés au même nonce et à la même clé E2EE.
    let gpus = gpu::verify_gpus(
        http,
        nras_url,
        nras_bearer,
        &evidence.gpu_evidence,
        &hex::encode(expected),
        evidence.nras.as_ref(),
    )
    .await?;

    Ok(AttestationReport {
        instance_id: evidence.instance_id.clone(),
        tcb_status: verified.status.clone(),
        advisory_ids: verified.advisory_ids.clone(),
        mr_td: hex::encode(td.mr_td),
        rtmrs: [
            hex::encode(td.rt_mr0),
            hex::encode(td.rt_mr1),
            hex::encode(td.rt_mr2),
            hex::encode(td.rt_mr3),
        ],
        key_possession_verified,
        gpus,
        reference: None,
    })
}

/// Âge maximal d'un collatéral fourni par la passerelle. Intel republie les informations TCB et
/// l'identité du QE chaque jour : un collatéral honnête a moins de 48 h.
const PROVIDED_COLLATERAL_MAX_AGE: u64 = 48 * 3600;

/// Le collatéral (informations TCB et identité du QE) a été émis il y a moins de 48 h.
fn collateral_is_recent(c: &dcap_qvl::QuoteCollateralV3, now: u64) -> bool {
    let issued = |json: &str, field: &str| -> Option<u64> {
        let v: serde_json::Value = serde_json::from_str(json).ok()?;
        rfc3339_secs(v[field].as_str().or_else(|| v["tcbInfo"][field].as_str())?)
    };
    [
        issued(&c.tcb_info, "issueDate"),
        issued(&c.qe_identity, "issueDate"),
    ]
    .into_iter()
    .all(|d| {
        d.is_some_and(|t| t <= now + 300 && now.saturating_sub(t) <= PROVIDED_COLLATERAL_MAX_AGE)
    })
}

/// `2026-12-01T10:01:18Z` → secondes Unix (UTC). Les fractions de seconde sont ignorées.
fn rfc3339_secs(s: &str) -> Option<u64> {
    let b = s.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || !s.ends_with('Z') {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (hh, mm, ss) = (n(11..13)?, n(14..16)?, n(17..19)?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || hh > 23 || mm > 59 || ss > 60 {
        return None;
    }
    // Jours depuis 1970 (algorithme de Howard Hinnant, calendrier grégorien).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400 + hh * 3600 + mm * 60 + ss).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc3339_dates() {
        assert_eq!(rfc3339_secs("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(rfc3339_secs("2026-12-01T10:01:18Z"), Some(1_796_119_278));
        assert_eq!(
            rfc3339_secs("2024-02-29T12:00:00.123Z"),
            Some(1_709_208_000)
        );
        assert_eq!(rfc3339_secs("2026-13-01T00:00:00Z"), None);
        assert_eq!(rfc3339_secs("hier"), None);
    }

    /// La liaison suit exactement le Python de référence :
    /// `hashlib.sha256((nonce + e2e_pubkey).encode()).hexdigest()`.
    #[test]
    fn binding_hashes_string_concatenation() {
        let got = expected_binding("ab", "cd==");
        assert_eq!(got, <[u8; 32]>::from(Sha256::digest(b"abcd==")));
    }
}
