//! Chiffrement de bout en bout Chutes : ML-KEM-768 + HKDF-SHA256 + ChaCha20-Poly1305.
//!
//! Format du protocole (référence : `chutesai/chutes-e2ee-transport`, `crypto.py`) :
//!
//! - Requête : `ct_kem (1088) ‖ nonce (12) ‖ chiffré ‖ tag (16)`. La clé symétrique vaut
//!   `HKDF-SHA256(ss, salt = ct_kem[..16], info = "e2e-req-v1")`. Le clair est le JSON de la
//!   requête, compressé en gzip, auquel on ajoute `e2e_response_pk` : la clé publique ML-KEM
//!   éphémère du client, en base64.
//! - Réponse : même format, encapsulée vers `e2e_response_pk`, avec `info = "e2e-resp-v1"`.
//! - Réponse en streaming (SSE) : un événement `{"e2e_init": base64(ct_kem)}` donne la clé du
//!   flux (`info = "e2e-stream-v1"`), puis chaque `{"e2e": base64(nonce ‖ chiffré ‖ tag)}` est
//!   un morceau. La référence prévoit aussi un événement `{"usage": …}` en clair ; en pratique
//!   (novembre 2026), Chutes ne l'envoie pas : l'usage n'est que dans les morceaux chiffrés.

use std::io::{Read, Write};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use hkdf::Hkdf;
use ml_kem::kem::{Decapsulate, Encapsulate, Kem, KeyExport, TryKeyInit};
use ml_kem::{MlKem768, ml_kem_768};
use sha2::Sha256;

use crate::chutes::Error;

/// Taille d'un chiffré ML-KEM-768.
pub const MLKEM_CT_SIZE: usize = 1088;
/// Taille d'une clé publique ML-KEM-768.
pub const MLKEM_PK_SIZE: usize = 1184;
const NONCE_SIZE: usize = 12;
const TAG_SIZE: usize = 16;

const INFO_REQ: &[u8] = b"e2e-req-v1";
const INFO_RESP: &[u8] = b"e2e-resp-v1";
const INFO_STREAM: &[u8] = b"e2e-stream-v1";

/// Clé privée éphémère qui permet de déchiffrer la réponse à une requête.
/// Elle ne quitte jamais la mémoire du client.
pub struct ResponseKey(ml_kem_768::DecapsulationKey);

/// Requête chiffrée, prête à envoyer à `/e2e/invoke`.
pub struct EncryptedRequest {
    /// Corps binaire à envoyer.
    pub blob: Vec<u8>,
    /// Clé qui déchiffrera la réponse.
    pub response_key: ResponseKey,
}

fn derive_key(shared_secret: &[u8], mlkem_ct: &[u8], info: &[u8]) -> [u8; 32] {
    let mut okm = [0u8; 32];
    Hkdf::<Sha256>::new(Some(&mlkem_ct[..16]), shared_secret)
        .expand(info, &mut okm)
        .expect("32 octets est une longueur HKDF valide");
    okm
}

fn random<const N: usize>() -> Result<[u8; N], Error> {
    let mut buf = [0u8; N];
    getrandom::fill(&mut buf).map_err(|e| Error::Crypto(format!("aléa indisponible : {e}")))?;
    Ok(buf)
}

fn gzip(data: &[u8]) -> Result<Vec<u8>, Error> {
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(data)
        .and_then(|_| enc.finish())
        .map_err(|e| Error::Crypto(format!("gzip : {e}")))
}

fn gunzip(data: &[u8]) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(data)
        .read_to_end(&mut out)
        .map_err(|e| Error::Crypto(format!("gunzip : {e}")))?;
    Ok(out)
}

/// Encapsule vers `pk`, puis chiffre `plaintext` : `ct_kem ‖ nonce ‖ chiffré ‖ tag`.
fn seal(
    pk: &ml_kem_768::EncapsulationKey,
    info: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>, Error> {
    let (ct, shared_secret) = pk.encapsulate();
    let key = derive_key(shared_secret.as_slice(), ct.as_slice(), info);
    let nonce = random::<NONCE_SIZE>()?;
    let sealed = ChaCha20Poly1305::new(&key.into())
        .encrypt(&Nonce::from(nonce), plaintext)
        .map_err(|_| Error::Crypto("échec du chiffrement ChaCha20-Poly1305".into()))?;
    let mut blob = Vec::with_capacity(MLKEM_CT_SIZE + NONCE_SIZE + sealed.len());
    blob.extend_from_slice(ct.as_slice());
    blob.extend_from_slice(&nonce);
    blob.extend_from_slice(&sealed);
    Ok(blob)
}

/// Inverse de [`seal`].
fn open(sk: &ml_kem_768::DecapsulationKey, info: &[u8], blob: &[u8]) -> Result<Vec<u8>, Error> {
    if blob.len() < MLKEM_CT_SIZE + NONCE_SIZE + TAG_SIZE {
        return Err(Error::Crypto(format!(
            "réponse chiffrée trop courte ({} octets)",
            blob.len()
        )));
    }
    let (ct, rest) = blob.split_at(MLKEM_CT_SIZE);
    let (nonce, sealed) = rest.split_at(NONCE_SIZE);
    let shared_secret = sk
        .decapsulate_slice(ct)
        .map_err(|_| Error::Crypto("chiffré ML-KEM invalide".into()))?;
    let key = derive_key(shared_secret.as_slice(), ct, info);
    let nonce: [u8; NONCE_SIZE] = nonce.try_into().expect("taille vérifiée");
    ChaCha20Poly1305::new(&key.into())
        .decrypt(&Nonce::from(nonce), sealed)
        .map_err(|_| Error::Crypto("authentification ChaCha20-Poly1305 échouée".into()))
}

/// Décode une clé publique ML-KEM-768 encodée en base64.
pub fn parse_public_key(pubkey_b64: &str) -> Result<ml_kem_768::EncapsulationKey, Error> {
    let bytes = B64
        .decode(pubkey_b64)
        .map_err(|e| Error::Crypto(format!("clé publique base64 invalide : {e}")))?;
    if bytes.len() != MLKEM_PK_SIZE {
        return Err(Error::Crypto(format!(
            "clé publique ML-KEM-768 de {} octets (attendu {MLKEM_PK_SIZE})",
            bytes.len()
        )));
    }
    ml_kem_768::EncapsulationKey::new_from_slice(&bytes)
        .map_err(|_| Error::Crypto("clé publique ML-KEM-768 invalide".into()))
}

/// Chiffre une requête JSON vers la clé publique d'une instance.
pub fn encrypt_request(
    instance_pubkey_b64: &str,
    payload: &serde_json::Value,
) -> Result<EncryptedRequest, Error> {
    let instance_pk = parse_public_key(instance_pubkey_b64)?;
    let (response_sk, response_pk) = MlKem768::generate_keypair();

    let mut payload = payload.clone();
    let obj = payload
        .as_object_mut()
        .ok_or_else(|| Error::Crypto("la requête doit être un objet JSON".into()))?;
    obj.insert(
        "e2e_response_pk".into(),
        B64.encode(response_pk.to_bytes().as_slice()).into(),
    );

    let plaintext = gzip(&serde_json::to_vec(&payload)?)?;
    let blob = seal(&instance_pk, INFO_REQ, &plaintext)?;
    Ok(EncryptedRequest {
        blob,
        response_key: ResponseKey(response_sk),
    })
}

impl ResponseKey {
    /// Déchiffre une réponse non streamée et renvoie le JSON en clair.
    pub fn decrypt_response(&self, blob: &[u8]) -> Result<serde_json::Value, Error> {
        let plaintext = gunzip(&open(&self.0, INFO_RESP, blob)?)?;
        Ok(serde_json::from_slice(&plaintext)?)
    }

    /// Dérive la clé du flux à partir de l'événement `e2e_init` (chiffré ML-KEM en base64).
    pub fn stream_key(&self, mlkem_ct_b64: &str) -> Result<StreamKey, Error> {
        let ct = B64
            .decode(mlkem_ct_b64)
            .map_err(|e| Error::Crypto(format!("e2e_init base64 invalide : {e}")))?;
        if ct.len() != MLKEM_CT_SIZE {
            return Err(Error::Crypto(format!(
                "e2e_init de {} octets (attendu {MLKEM_CT_SIZE})",
                ct.len()
            )));
        }
        let shared_secret = self
            .0
            .decapsulate_slice(&ct)
            .map_err(|_| Error::Crypto("chiffré ML-KEM invalide".into()))?;
        Ok(StreamKey(derive_key(
            shared_secret.as_slice(),
            &ct,
            INFO_STREAM,
        )))
    }
}

/// Clé symétrique d'une réponse en streaming : chaque morceau vaut
/// `base64(nonce (12) ‖ chiffré ‖ tag (16))`, sans compression.
pub struct StreamKey([u8; 32]);

impl StreamKey {
    /// Déchiffre un événement `e2e`. Le clair est une ou plusieurs lignes SSE (`data: {...}`).
    pub fn decrypt_chunk(&self, chunk_b64: &str) -> Result<String, Error> {
        let raw = B64
            .decode(chunk_b64)
            .map_err(|e| Error::Crypto(format!("morceau base64 invalide : {e}")))?;
        if raw.len() < NONCE_SIZE + TAG_SIZE {
            return Err(Error::Crypto("morceau chiffré trop court".into()));
        }
        let (nonce, sealed) = raw.split_at(NONCE_SIZE);
        let nonce: [u8; NONCE_SIZE] = nonce.try_into().expect("taille vérifiée");
        let plain = ChaCha20Poly1305::new(&self.0.into())
            .decrypt(&Nonce::from(nonce), sealed)
            .map_err(|_| Error::Crypto("authentification ChaCha20-Poly1305 échouée".into()))?;
        String::from_utf8(plain).map_err(|_| Error::Crypto("morceau non UTF-8".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Simule l'instance : elle déchiffre la requête, puis chiffre une réponse vers `e2e_response_pk`.
    #[test]
    fn round_trip_matches_instance_side() {
        let (instance_sk, instance_pk) = MlKem768::generate_keypair();
        let pk_b64 = B64.encode(instance_pk.to_bytes().as_slice());

        let payload =
            serde_json::json!({"model": "m", "messages": [{"role": "user", "content": "salut"}]});
        let req = encrypt_request(&pk_b64, &payload).unwrap();

        // Côté instance.
        let received: serde_json::Value = serde_json::from_slice(
            &gunzip(&open(&instance_sk, INFO_REQ, &req.blob).unwrap()).unwrap(),
        )
        .unwrap();
        assert_eq!(received["messages"], payload["messages"]);
        let client_pk = parse_public_key(received["e2e_response_pk"].as_str().unwrap()).unwrap();
        let answer = serde_json::json!({"choices": [{"message": {"content": "bonjour"}}]});
        let resp_blob = seal(
            &client_pk,
            INFO_RESP,
            &gzip(&serde_json::to_vec(&answer).unwrap()).unwrap(),
        )
        .unwrap();

        // Côté client.
        assert_eq!(
            req.response_key.decrypt_response(&resp_blob).unwrap(),
            answer
        );
    }

    /// Simule un flux : l'instance encapsule une clé de flux vers le client, puis chiffre un morceau.
    #[test]
    fn stream_round_trip() {
        let (instance_sk, instance_pk) = MlKem768::generate_keypair();
        let pk_b64 = B64.encode(instance_pk.to_bytes().as_slice());
        let req = encrypt_request(&pk_b64, &serde_json::json!({"x": 1})).unwrap();
        let received: serde_json::Value = serde_json::from_slice(
            &gunzip(&open(&instance_sk, INFO_REQ, &req.blob).unwrap()).unwrap(),
        )
        .unwrap();
        let client_pk = parse_public_key(received["e2e_response_pk"].as_str().unwrap()).unwrap();

        let (ct, ss) = client_pk.encapsulate();
        let key = derive_key(ss.as_slice(), ct.as_slice(), INFO_STREAM);
        let nonce = [7u8; NONCE_SIZE];
        let line = "data: {\"choices\":[{\"delta\":{\"content\":\"bon\"}}]}";
        let sealed = ChaCha20Poly1305::new(&key.into())
            .encrypt(&Nonce::from(nonce), line.as_bytes())
            .unwrap();
        let chunk = B64.encode([nonce.as_slice(), &sealed].concat());

        let sk = req
            .response_key
            .stream_key(&B64.encode(ct.as_slice()))
            .unwrap();
        assert_eq!(sk.decrypt_chunk(&chunk).unwrap(), line);
        let mut bad = B64.decode(&chunk).unwrap();
        bad[20] ^= 1;
        assert!(sk.decrypt_chunk(&B64.encode(bad)).is_err());
    }

    #[test]
    fn tampered_response_is_rejected() {
        let (instance_sk, instance_pk) = MlKem768::generate_keypair();
        let pk_b64 = B64.encode(instance_pk.to_bytes().as_slice());
        let req = encrypt_request(&pk_b64, &serde_json::json!({"x": 1})).unwrap();
        let received: serde_json::Value = serde_json::from_slice(
            &gunzip(&open(&instance_sk, INFO_REQ, &req.blob).unwrap()).unwrap(),
        )
        .unwrap();
        let client_pk = parse_public_key(received["e2e_response_pk"].as_str().unwrap()).unwrap();
        let mut blob = seal(&client_pk, INFO_RESP, &gzip(b"{}").unwrap()).unwrap();
        let last = blob.len() - 1;
        blob[last] ^= 1;
        assert!(req.response_key.decrypt_response(&blob).is_err());
    }
}
