//! Fraîcheur vérifiable des attestations partagées, grâce au beacon public drand.
//!
//! En accès direct, le client tire son propre nonce aléatoire : la preuve est forcément fraîche.
//! Via la passerelle, une même preuve sert à tous les clients pendant quelques minutes, pour
//! respecter les limites de Chutes. Le nonce est alors le hasard d'un tour du réseau drand
//! « quicknet » (League of Entropy), signé en BLS et publié toutes les 3 secondes. Ce hasard est
//! imprévisible avant son tour : une preuve qui le contient a forcément été produite après.
//!
//! Le client vérifie lui-même :
//! 1. la signature BLS du tour, avec la clé publique de quicknet inscrite ici ;
//! 2. que le tour est récent (au plus [`MAX_AGE_SECS`]) et pas dans le futur ;
//! 3. que le nonce de l'attestation est bien `hex(SHA256(signature))`.
//!
//! La passerelle ne peut donc ni inventer un tour, ni rejouer une vieille preuve.

use drand_verify::{G2PubkeyRfc, Pubkey, derive_randomness};
use serde::{Deserialize, Serialize};

use crate::chutes::Error;

/// Clé publique du réseau drand quicknet (schéma `bls-unchained-g1-rfc9380`).
/// Source : `https://api.drand.sh/52db9ba70e0cc0f6eaf7803dd07447a1f5477735fd3f661792ba94600c84e971/info`.
const QUICKNET_PUBKEY: &str = "83cf0f2896adee7eb8b5f01fcad3912212c437e0073e911fb90022d3e760183c8c4b450b6a0a6c3ac6a5776a2d1064510d1fec758c921cc22b0e17e63aaf4bcb5ed66304de9cf809bd274ca73bab4af5a6e9c76a4bc09e76eae8991ef5ece45a";
/// Identifiant (hash de chaîne) de quicknet, pour les URL des relais.
pub const QUICKNET_CHAIN: &str = "52db9ba70e0cc0f6eaf7803dd07447a1f5477735fd3f661792ba94600c84e971";
const QUICKNET_GENESIS: u64 = 1_692_803_367;
const QUICKNET_PERIOD: u64 = 3;

/// Âge maximal accepté pour le tour drand d'une attestation partagée.
pub const MAX_AGE_SECS: u64 = 10 * 60;
/// Tolérance pour une horloge locale en retard.
const MAX_CLOCK_SKEW_SECS: u64 = 60;

/// Un tour drand quicknet, tel que publié par les relais (`/public/latest`).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Beacon {
    pub round: u64,
    /// Signature BLS du tour, en hex.
    pub signature: String,
}

/// Résultat d'une vérification réussie.
#[derive(Debug, Clone)]
pub struct Freshness {
    pub round: u64,
    /// Âge du tour au moment de la vérification, en secondes.
    pub age_secs: u64,
    /// Nonce d'attestation dérivé du tour : `hex(SHA256(signature))`.
    pub nonce_hex: String,
}

/// Heure de publication d'un tour quicknet (secondes Unix).
pub fn round_time(round: u64) -> u64 {
    QUICKNET_GENESIS + round.saturating_sub(1) * QUICKNET_PERIOD
}

/// Nonce d'attestation dérivé d'une signature de tour (64 caractères hex).
pub fn nonce_from_signature(signature: &[u8]) -> String {
    hex::encode(derive_randomness(signature))
}

impl Beacon {
    /// Vérifie le tour à l'instant `now` (secondes Unix) et renvoie le nonce qui en dérive.
    pub fn verify_at(&self, now: u64) -> Result<Freshness, Error> {
        let fail = |m: String| Error::Attestation(format!("beacon drand : {m}"));
        let sig = hex::decode(&self.signature).map_err(|e| fail(format!("signature hex : {e}")))?;
        let pk_bytes = hex::decode(QUICKNET_PUBKEY).expect("clé quicknet valide");
        let pk = G2PubkeyRfc::from_variable(&pk_bytes).expect("clé quicknet valide");
        let valid = pk
            .verify(self.round, b"", &sig)
            .map_err(|e| fail(format!("vérification BLS : {e}")))?;
        if !valid {
            return Err(fail(format!(
                "signature invalide pour le tour {}",
                self.round
            )));
        }

        let published = round_time(self.round);
        if published > now + MAX_CLOCK_SKEW_SECS {
            return Err(fail(format!(
                "tour {} dans le futur ({} s d'avance) : horloge locale fausse ?",
                self.round,
                published - now
            )));
        }
        let age_secs = now.saturating_sub(published);
        if age_secs > MAX_AGE_SECS {
            return Err(fail(format!(
                "tour {} trop ancien ({age_secs} s, maximum {MAX_AGE_SECS} s)",
                self.round
            )));
        }
        Ok(Freshness {
            round: self.round,
            age_secs,
            nonce_hex: nonce_from_signature(&sig),
        })
    }

    /// Vérifie le tour à l'heure actuelle.
    pub fn verify_now(&self) -> Result<Freshness, Error> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| Error::Other("horloge système avant 1970".into()))?
            .as_secs();
        self.verify_at(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tour réel de quicknet, récupéré sur api.drand.sh.
    fn real() -> Beacon {
        Beacon {
            round: 34_325_565,
            signature: "b94538b3bf2e616b05b2a1a755ccb7dda5b7b28a240c903a97985016f8b88c9ac507231982282e5e0bde800f889adc25".into(),
        }
    }

    #[test]
    fn accepts_real_round_and_derives_drand_randomness() {
        let b = real();
        let f = b.verify_at(round_time(b.round) + 30).unwrap();
        assert_eq!(f.age_secs, 30);
        // Le relais publie aussi `randomness` : notre dérivation doit donner la même valeur.
        assert_eq!(
            f.nonce_hex,
            "10cdf504ab151be5efb93b33fcd8fc86f8bfd731c0bf3d4165544aaa46fd199f"
        );
    }

    #[test]
    fn rejects_forged_or_mismatched_round() {
        let mut b = real();
        b.round += 1;
        assert!(b.verify_at(round_time(b.round)).is_err());
        let mut b = real();
        b.signature.replace_range(0..2, "a9");
        assert!(b.verify_at(round_time(b.round)).is_err());
    }

    #[test]
    fn rejects_stale_and_future_rounds() {
        let b = real();
        let t = round_time(b.round);
        assert!(b.verify_at(t + MAX_AGE_SECS + 1).is_err());
        assert!(b.verify_at(t - MAX_CLOCK_SKEW_SECS - 1).is_err());
        assert!(b.verify_at(t + MAX_AGE_SECS).is_ok());
    }
}
