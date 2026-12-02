//! Vérification des GPU NVIDIA en mode confidentiel, via le service NRAS de NVIDIA.
//!
//! Référence : `NVIDIA/nvtrust`, `attestation_sdk` (`attest_gpu_remote.py`, `nras_utils.py`),
//! et `chutes-api` (`verify_gpu_evidence`). Le nonce envoyé à NRAS est la même liaison que dans
//! le quote TDX : `SHA256(nonce_hex ‖ e2e_pubkey_b64)`, en hex.
//!
//! NRAS renvoie `[["JWT", jeton_global], {"GPU-0": jeton_gpu, ...}]`. Chaque jeton est signé en
//! ES384 par une clé publiée dans le JWKS de NVIDIA. Le jeton global contient, pour chaque GPU,
//! `SHA-256(jeton_gpu)` : on vérifie donc la signature de chaque jeton, ce lien, le nonce, la
//! validité temporelle et les claims de résultat.

use std::collections::BTreeMap;
use web_time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::{STANDARD as B64, URL_SAFE_NO_PAD as B64URL};
use p384::ecdsa::signature::Verifier;
use p384::ecdsa::{Signature, VerifyingKey};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::chutes::Error;

pub const NRAS_GPU_URL: &str = "https://nras.attestation.nvidia.com/v3/attest/gpu";
pub const NRAS_JWKS_URL: &str = "https://nras.attestation.nvidia.com/.well-known/jwks.json";
pub const NRAS_ISSUER: &str = "https://nras.attestation.nvidia.com";
const CLAIMS_VERSION: &str = "3.0";
/// Tolérance d'horloge pour `nbf` / `exp`.
const CLOCK_SKEW_SECS: u64 = 300;

/// Résultat de l'attestation d'un GPU.
#[derive(Debug, Clone)]
pub struct GpuReport {
    pub name: String,
    pub hwmodel: String,
    pub driver_version: String,
    pub vbios_version: String,
}

fn fail(msg: impl Into<String>) -> Error {
    Error::Attestation(format!("GPU : {}", msg.into()))
}

#[derive(Deserialize)]
struct Jwks {
    keys: Vec<Jwk>,
    /// Clés venues d'ailleurs que de NVIDIA (la passerelle) : chacune doit alors être signée par
    /// un intermédiaire NVIDIA fixé dans le code ([`NRAS_INTERMEDIATES`]).
    #[serde(skip)]
    pinned_only: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct Jwk {
    kid: String,
    #[serde(default)]
    x5c: Vec<String>,
}

/// Attestation NVIDIA jointe à la preuve par la passerelle : la réponse de NRAS pour la liaison
/// `binding`, et les clés de ses jetons. La passerelle ne peut pas la falsifier : les jetons sont
/// signés par NVIDIA, liés au nonce drand et à la clé de l'instance, et leurs clés doivent être
/// signées par un intermédiaire NVIDIA fixé ici.
#[derive(Debug, Clone, Deserialize)]
pub struct NrasBundle {
    binding: String,
    response: Value,
    #[serde(default)]
    keys: Vec<Jwk>,
}

/// Intermédiaires NVIDIA qui signent les clés des jetons NRAS (« NVIDIA Attestation Service GPU
/// Intermediate 004 » jusqu'en 2029 et « 005 » jusqu'en 2030), relevés le 2 décembre 2026 dans le
/// JWKS de NVIDIA. NVIDIA change de clé de jeton plusieurs fois par jour, pas d'intermédiaire :
/// avec eux, une clé reçue de la passerelle se vérifie sans demander quoi que ce soit à NVIDIA.
const NRAS_INTERMEDIATES: &str = include_str!("nras_intermediates.pem");

/// La clé d'un jeton est en cours de validité et signée par un intermédiaire fixé.
fn check_pinned_chain(leaf: &x509_parser::certificate::X509Certificate<'_>) -> Result<(), Error> {
    use p384::ecdsa::DerSignature;
    use rsa::pkcs8::DecodePublicKey;
    use rsa::signature::Verifier as _;
    use x509_parser::time::ASN1Time;

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| fail("horloge système invalide"))?
        .as_secs();
    let at = ASN1Time::from_timestamp(now as i64).map_err(|_| fail("horloge système invalide"))?;
    if !leaf.validity().is_valid_at(at) {
        return Err(fail("clé de jeton NVIDIA hors de sa période de validité"));
    }
    let tbs: &[u8] = leaf.tbs_certificate.as_ref();
    let sig = leaf.signature_value.data.as_ref();
    let alg = leaf.signature_algorithm.algorithm.to_id_string();
    for pem in x509_parser::pem::Pem::iter_from_buffer(NRAS_INTERMEDIATES.as_bytes()) {
        let pem = pem.map_err(|_| fail("intermédiaires NVIDIA intégrés illisibles"))?;
        let (_, int) = x509_parser::parse_x509_certificate(&pem.contents)
            .map_err(|_| fail("intermédiaire NVIDIA intégré illisible"))?;
        if int.subject().as_raw() != leaf.issuer().as_raw() || !int.validity().is_valid_at(at) {
            continue;
        }
        let ok = match alg.as_str() {
            // sha256WithRSAEncryption
            "1.2.840.113549.1.1.11" => rsa::PublicKey::from_public_key_der(int.public_key().raw)
                .ok()
                .zip(rsa::pkcs1v15::Signature::try_from(sig).ok())
                .is_some_and(|(pk, s)| {
                    rsa::pkcs1v15::VerifyingKey::<Sha256>::new(pk)
                        .verify(tbs, &s)
                        .is_ok()
                }),
            // ecdsa-with-SHA384
            "1.2.840.10045.4.3.3" => {
                VerifyingKey::from_sec1_bytes(&int.public_key().subject_public_key.data)
                    .ok()
                    .zip(DerSignature::from_bytes(sig).ok())
                    .is_some_and(|(k, s)| k.verify(tbs, &s).is_ok())
            }
            _ => false,
        };
        if ok {
            return Ok(());
        }
    }
    Err(fail(
        "clé de jeton non signée par un intermédiaire NVIDIA connu",
    ))
}

/// Clés publiques de NVIDIA, gardées une heure : elles changent rarement, et chaque
/// téléchargement montre à NVIDIA l'adresse IP de l'appareil.
static JWKS_CACHE: std::sync::Mutex<Option<(web_time::Instant, std::sync::Arc<Jwks>)>> =
    std::sync::Mutex::new(None);
const JWKS_TTL: std::time::Duration = std::time::Duration::from_secs(3600);

/// Clés publiques de NVIDIA, prises directement chez NVIDIA (jamais par la passerelle, qui
/// pourrait sinon en substituer d'autres). `fresh` force un nouveau téléchargement.
async fn nvidia_keys(http: &reqwest::Client, fresh: bool) -> Result<std::sync::Arc<Jwks>, Error> {
    if !fresh
        && let Ok(cache) = JWKS_CACHE.lock()
        && let Some((at, keys)) = cache.as_ref()
        && at.elapsed() < JWKS_TTL
    {
        return Ok(keys.clone());
    }
    let keys: std::sync::Arc<Jwks> =
        std::sync::Arc::new(http.get(NRAS_JWKS_URL).send().await?.json().await?);
    debug_assert!(!keys.pinned_only);
    if let Ok(mut cache) = JWKS_CACHE.lock() {
        *cache = Some((web_time::Instant::now(), keys.clone()));
    }
    Ok(keys)
}

/// Vérifie la signature ES384 d'un JWT et renvoie ses claims.
fn verify_jwt(token: &str, jwks: &Jwks) -> Result<Value, Error> {
    let mut parts = token.split('.');
    let (Some(h), Some(p), Some(s), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(fail("jeton NRAS mal formé"));
    };
    let header: Value = serde_json::from_slice(
        &B64URL
            .decode(h)
            .map_err(|_| fail("en-tête du jeton illisible"))?,
    )?;
    if header["alg"] != "ES384" {
        return Err(fail(format!(
            "algorithme de jeton inattendu : {}",
            header["alg"]
        )));
    }
    let kid = header["kid"]
        .as_str()
        .ok_or_else(|| fail("jeton sans kid"))?;
    let jwk = jwks
        .keys
        .iter()
        .find(|k| k.kid == kid)
        .ok_or_else(|| fail(format!("clé {kid} absente du JWKS NVIDIA")))?;
    let cert_der = B64
        .decode(
            jwk.x5c
                .first()
                .ok_or_else(|| fail("clé JWKS sans certificat x5c"))?,
        )
        .map_err(|_| fail("certificat x5c illisible"))?;
    let (_, cert) = x509_parser::parse_x509_certificate(&cert_der)
        .map_err(|e| fail(format!("certificat x5c invalide : {e}")))?;
    if jwks.pinned_only {
        check_pinned_chain(&cert)?;
    }
    let key = VerifyingKey::from_sec1_bytes(&cert.public_key().subject_public_key.data)
        .map_err(|_| fail("clé de signature NVIDIA non P-384"))?;

    let sig_bytes = B64URL
        .decode(s)
        .map_err(|_| fail("signature du jeton illisible"))?;
    let sig = Signature::from_slice(&sig_bytes).map_err(|_| fail("signature ES384 mal formée"))?;
    key.verify(format!("{h}.{p}").as_bytes(), &sig)
        .map_err(|_| fail("signature du jeton NRAS invalide"))?;

    Ok(serde_json::from_slice(
        &B64URL
            .decode(p)
            .map_err(|_| fail("claims du jeton illisibles"))?,
    )?)
}

/// Vérifie l'émetteur, la fenêtre de validité et le nonce, communs à tous les jetons.
fn check_common(claims: &Value, expected_nonce: &str, now: u64, what: &str) -> Result<(), Error> {
    if claims["iss"] != NRAS_ISSUER {
        return Err(fail(format!(
            "{what} : émetteur inattendu {}",
            claims["iss"]
        )));
    }
    let exp = claims["exp"]
        .as_u64()
        .ok_or_else(|| fail(format!("{what} : exp absent")))?;
    let nbf = claims["nbf"].as_u64().unwrap_or(0);
    if now > exp + CLOCK_SKEW_SECS || now + CLOCK_SKEW_SECS < nbf {
        return Err(fail(format!("{what} : jeton expiré ou pas encore valide")));
    }
    if claims["eat_nonce"].as_str() != Some(expected_nonce) {
        return Err(fail(format!(
            "{what} : nonce {} au lieu de {expected_nonce}",
            claims["eat_nonce"]
        )));
    }
    Ok(())
}

/// Claims d'un GPU qui doivent valoir `true`.
const REQUIRED_TRUE: &[&str] = &[
    "x-nvidia-gpu-attestation-report-parsed",
    "x-nvidia-gpu-attestation-report-signature-verified",
    "x-nvidia-gpu-attestation-report-cert-chain-validated",
    "x-nvidia-gpu-attestation-report-nonce-match",
    "x-nvidia-gpu-arch-check",
    "x-nvidia-gpu-driver-rim-signature-verified",
    "x-nvidia-gpu-driver-rim-cert-validated",
    "x-nvidia-gpu-driver-rim-measurements-available",
    "x-nvidia-gpu-vbios-rim-signature-verified",
    "x-nvidia-gpu-vbios-rim-cert-validated",
    "x-nvidia-gpu-vbios-rim-measurements-available",
    "secboot",
];

fn check_gpu_claims(name: &str, c: &Value) -> Result<GpuReport, Error> {
    for claim in REQUIRED_TRUE {
        if c[claim] != Value::Bool(true) {
            return Err(fail(format!("{name} : {claim} = {}", c[claim])));
        }
    }
    if c["measres"] != "success" {
        return Err(fail(format!("{name} : mesures {}", c["measres"])));
    }
    if c["dbgstat"] != "disabled" {
        return Err(fail(format!("{name} : debug {}", c["dbgstat"])));
    }
    let s = |k: &str| c[k].as_str().unwrap_or("?").to_string();
    Ok(GpuReport {
        name: name.to_string(),
        hwmodel: s("hwmodel"),
        driver_version: s("x-nvidia-gpu-driver-version"),
        vbios_version: s("x-nvidia-gpu-vbios-version"),
    })
}

/// Vérifie la réponse NRAS (jetons déjà récupérés) contre le JWKS.
fn verify_nras_response(
    resp: &Value,
    jwks: &Jwks,
    expected_nonce: &str,
    expected_gpus: usize,
    now: u64,
) -> Result<Vec<GpuReport>, Error> {
    let overall_token = resp[0][1]
        .as_str()
        .filter(|_| resp[0][0] == "JWT")
        .ok_or_else(|| fail("réponse NRAS sans jeton global"))?;
    let detached: BTreeMap<String, String> = serde_json::from_value(resp[1].clone())
        .map_err(|_| fail("réponse NRAS sans jetons par GPU"))?;

    let overall = verify_jwt(overall_token, jwks)?;
    check_common(&overall, expected_nonce, now, "jeton global")?;
    if overall["x-nvidia-overall-att-result"] != Value::Bool(true) {
        return Err(fail(
            "NVIDIA rejette l'attestation (x-nvidia-overall-att-result)",
        ));
    }

    let submods = overall["submods"]
        .as_object()
        .ok_or_else(|| fail("jeton global sans submods"))?;
    if submods.len() != expected_gpus || detached.len() != expected_gpus {
        return Err(fail(format!(
            "{expected_gpus} GPU fournis, {} attestés, {} jetons",
            submods.len(),
            detached.len()
        )));
    }

    let mut reports = Vec::new();
    for (name, digest) in submods {
        let token = detached
            .get(name)
            .ok_or_else(|| fail(format!("jeton manquant pour {name}")))?;
        // Lien jeton global → jeton GPU : ["DIGEST", ["SHA-256", hex]].
        let expected_digest = digest[1][1].as_str().filter(|_| digest[1][0] == "SHA-256");
        if expected_digest != Some(hex::encode(Sha256::digest(token.as_bytes())).as_str()) {
            return Err(fail(format!(
                "{name} : condensat du jeton différent du jeton global"
            )));
        }
        let claims = verify_jwt(token, jwks)?;
        check_common(&claims, expected_nonce, now, name)?;
        reports.push(check_gpu_claims(name, &claims)?);
    }
    reports.sort_by_key(|r| {
        let index = r
            .name
            .trim_start_matches("GPU-")
            .parse::<u32>()
            .unwrap_or(u32::MAX);
        (index, r.name.clone())
    });
    Ok(reports)
}

/// Fait attester par NRAS la preuve GPU d'une instance. `binding_hex` est le nonce attendu.
/// `bundled` : l'attestation jointe par la passerelle. Si elle est valable, rien n'est demandé
/// à NVIDIA ni au relais ; sinon, on fait comme sans elle.
/// `nras_url` : NRAS lui-même, ou le relais de la passerelle (NRAS refuse les navigateurs, et le
/// relais lui cache l'IP du client pour chaque vérification). Le relais ne peut pas tricher : les
/// jetons sont vérifiés ici avec les clés publiques prises directement chez NVIDIA, au plus une
/// fois par heure (NVIDIA voit alors l'IP de l'appareil, mais rien de la vérification).
pub async fn verify_gpus(
    http: &reqwest::Client,
    nras_url: &str,
    nras_bearer: Option<&str>,
    gpu_evidence: &[Value],
    binding_hex: &str,
    bundled: Option<&NrasBundle>,
) -> Result<Vec<GpuReport>, Error> {
    if gpu_evidence.is_empty() {
        return Err(fail("aucune preuve GPU fournie"));
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| fail("horloge système invalide"))?
        .as_secs();
    if let Some(b) = bundled.filter(|b| b.binding == binding_hex) {
        let jwks = Jwks {
            keys: b.keys.clone(),
            pinned_only: true,
        };
        if let Ok(r) =
            verify_nras_response(&b.response, &jwks, binding_hex, gpu_evidence.len(), now)
        {
            return Ok(r);
        }
    }
    let arch = gpu_evidence[0]["arch"]
        .as_str()
        .ok_or_else(|| fail("architecture GPU absente"))?;
    let mut evidence_list = Vec::new();
    for g in gpu_evidence {
        if g["arch"] != arch {
            return Err(fail("architectures GPU incohérentes"));
        }
        evidence_list.push(serde_json::json!({
            "evidence": g["evidence"],
            "certificate": g["certificate"],
        }));
    }
    let body = serde_json::json!({
        "nonce": binding_hex,
        "arch": arch,
        "evidence_list": evidence_list,
        "claims_version": CLAIMS_VERSION,
    });

    let mut req = http.post(nras_url).json(&body);
    if let Some(b) = nras_bearer {
        req = req.bearer_auth(b);
    }
    let resp = req.send().await?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        return Err(fail(format!("NRAS a répondu {status} : {text}")));
    }
    let resp: Value = serde_json::from_str(&text)?;
    let keys = nvidia_keys(http, false).await?;
    match verify_nras_response(&resp, &keys, binding_hex, gpu_evidence.len(), now) {
        Ok(r) => Ok(r),
        // NVIDIA a peut-être changé de clé depuis la mise en cache : une seule nouvelle tentative.
        Err(_) => {
            let keys = nvidia_keys(http, true).await?;
            verify_nras_response(&resp, &keys, binding_hex, gpu_evidence.len(), now)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn gpu_claims() -> Value {
        let mut c = json!({"measres": "success", "dbgstat": "disabled", "hwmodel": "GB20X"});
        for k in REQUIRED_TRUE {
            c[*k] = Value::Bool(true);
        }
        c
    }

    #[test]
    fn healthy_gpu_claims_pass() {
        assert!(check_gpu_claims("GPU-0", &gpu_claims()).is_ok());
    }

    #[test]
    fn any_failed_gpu_claim_is_rejected() {
        for k in REQUIRED_TRUE {
            let mut c = gpu_claims();
            c[*k] = Value::Bool(false);
            assert!(
                check_gpu_claims("GPU-0", &c).is_err(),
                "{k} aurait dû échouer"
            );
        }
        let mut c = gpu_claims();
        c["dbgstat"] = json!("enabled");
        assert!(check_gpu_claims("GPU-0", &c).is_err());
    }

    #[test]
    fn nonce_and_expiry_are_enforced() {
        let c = json!({"iss": NRAS_ISSUER, "eat_nonce": "aa", "nbf": 1000, "exp": 2000});
        assert!(check_common(&c, "aa", 1500, "t").is_ok());
        assert!(check_common(&c, "bb", 1500, "t").is_err());
        assert!(check_common(&c, "aa", 2000 + CLOCK_SKEW_SECS + 1, "t").is_err());
        let wrong_iss = json!({"iss": "https://evil", "eat_nonce": "aa", "nbf": 1000, "exp": 2000});
        assert!(check_common(&wrong_iss, "aa", 1500, "t").is_err());
    }

    /// Une clé reçue de la passerelle doit être signée par un intermédiaire fixé. L'intermédiaire
    /// lui-même (signé par la racine NVIDIA, pas par un intermédiaire) est donc refusé comme clé.
    #[test]
    fn key_not_signed_by_pinned_intermediate_is_rejected() {
        let pem = x509_parser::pem::Pem::iter_from_buffer(NRAS_INTERMEDIATES.as_bytes())
            .next()
            .unwrap()
            .unwrap();
        let (_, cert) = x509_parser::parse_x509_certificate(&pem.contents).unwrap();
        assert!(check_pinned_chain(&cert).is_err());
    }

    #[test]
    fn pinned_intermediates_are_readable() {
        let n = x509_parser::pem::Pem::iter_from_buffer(NRAS_INTERMEDIATES.as_bytes())
            .map(|p| p.unwrap())
            .filter(|p| x509_parser::parse_x509_certificate(&p.contents).is_ok())
            .count();
        assert_eq!(n, 2);
    }

    #[test]
    fn forged_token_signature_is_rejected() {
        let jwks = Jwks {
            keys: vec![],
            pinned_only: false,
        };
        let fake = format!(
            "{}.{}.{}",
            B64URL.encode(br#"{"alg":"ES384","kid":"x"}"#),
            B64URL.encode(b"{}"),
            B64URL.encode([0u8; 96])
        );
        assert!(verify_jwt(&fake, &jwks).is_err());
    }
}
