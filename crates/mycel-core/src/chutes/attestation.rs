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
    // `fetch_and_verify` lit l'heure avec `std::time`, qui plante dans le navigateur (wasm32) :
    // on récupère le collatéral puis on vérifie avec l'heure de `web_time`.
    let collateral =
        dcap_qvl::collateral::CollateralClient::with_default_http(dcap_qvl::PHALA_PCCS_URL)
            .map_err(|e| fail(format!("client DCAP : {e:#}")))?
            .fetch(&quote)
            .await
            .map_err(|e| fail(format!("collatéral DCAP indisponible : {e:#}")))?;
    let now = web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_err(|_| fail("horloge locale avant 1970"))?
        .as_secs();
    let verified = dcap_qvl::verify::verify(&quote, &collateral, now)
        .map_err(|e| fail(format!("vérification DCAP du quote TDX échouée : {e:#}")))?;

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

#[cfg(test)]
mod tests {
    use super::*;

    /// La liaison suit exactement le Python de référence :
    /// `hashlib.sha256((nonce + e2e_pubkey).encode()).hexdigest()`.
    #[test]
    fn binding_hashes_string_concatenation() {
        let got = expected_binding("ab", "cd==");
        assert_eq!(got, <[u8; 32]>::from(Sha256::digest(b"abcd==")));
    }
}
