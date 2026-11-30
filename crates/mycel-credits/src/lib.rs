//! Crédits anonymes : des jetons au porteur, signés à l'aveugle (RSA, RFC 9474, variante
//! RSABSSA-SHA384-PSS-Randomized).
//!
//! **Principe.** Le client tire un message aléatoire, le « cache » (aveugle) et l'envoie à la
//! passerelle, qui débite son compte et signe sans voir le message. Le client retire le cache :
//! il obtient un jeton (message, signature) valable, que la passerelle n'a jamais vu. Plus tard,
//! le jeton crédite **un autre compte** : la passerelle vérifie la signature et note le jeton
//! comme dépensé, sans pouvoir le relier au retrait d'origine.
//!
//! **Valeurs.** Une clé par valeur, en puissances de 2 centimes (1 ¢ à 655,36 $). Un montant
//! se décompose en quelques jetons. La valeur d'un jeton est fixée par la clé qui l'a signé :
//! le client ne peut pas la changer.
//!
//! **Même clé pour tous.** Une passerelle malveillante pourrait donner une clé différente à
//! chaque client pour reconnaître ses jetons. Le client compare donc l'empreinte du jeu de clés
//! ([`PublicKeys::fingerprint`]) à une empreinte publiée.

use std::collections::BTreeMap;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use blind_rsa_signatures::{
    BlindMessage, BlindSignature, BlindingResult, DefaultRng,
    KeyPairSha384PSSRandomized as KeyPair, MessageRandomizer,
    PublicKeySha384PSSRandomized as PublicKey, Secret, SecretKeySha384PSSRandomized as SecretKey,
    Signature,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Valeurs des jetons, en centimes : 1, 2, 4 … 65 536.
pub const DENOMS_CENTS: [u64; 17] = {
    let mut d = [0u64; 17];
    let mut i = 0;
    while i < 17 {
        d[i] = 1 << i;
        i += 1;
    }
    d
};
/// Un centime en nano-dollars (unité du registre de la passerelle).
pub const NANO_PER_CENT: i64 = 10_000_000;
/// Jetons au plus par retrait ou par dépôt.
pub const MAX_TOKENS_PER_REQUEST: usize = 64;
/// Taille des clés RSA.
pub const KEY_BITS: usize = 2048;
/// Taille du message aléatoire d'un jeton.
pub const MSG_LEN: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

fn err(m: impl Into<String>) -> Error {
    Error(m.into())
}

fn b64(bytes: &[u8]) -> String {
    B64.encode(bytes)
}

fn unb64(s: &str, what: &str) -> Result<Vec<u8>, Error> {
    // Plafond large (une signature RSA-2048 fait 256 octets) : rien d'énorme n'est décodé.
    if s.len() > 2048 {
        return Err(err(format!("{what} trop long")));
    }
    B64.decode(s).map_err(|_| err(format!("{what} illisible")))
}

/// Décompose un montant en jetons, du plus gros au plus petit.
pub fn split_cents(mut cents: u64) -> Vec<u64> {
    let mut out = Vec::new();
    for &d in DENOMS_CENTS.iter().rev() {
        while cents >= d {
            out.push(d);
            cents -= d;
        }
    }
    out
}

/// Un jeton au porteur : qui le détient peut le dépenser une fois.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Token {
    /// Valeur, en centimes.
    pub d: u64,
    /// Message aléatoire (32 octets).
    pub m: String,
    /// Aléa de préparation du message (RFC 9474, variante Randomized).
    pub r: String,
    /// Signature.
    pub s: String,
}

/// Demande de signature : un message aveuglé, pour une valeur.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlindRequest {
    pub d: u64,
    pub b: String,
}

/// Clé publique d'une valeur, telle que publiée par la passerelle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyInfo {
    pub d: u64,
    /// Clé publique RSA, DER (SPKI), en base64url.
    pub pk: String,
}

/// Identifiant d'un jeton dépensé : on ne garde que lui, pas le jeton.
pub fn spent_id(d: u64, msg: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"mycel-credit-v1");
    h.update(d.to_be_bytes());
    h.update(msg);
    h.finalize().into()
}

/// Jeu de clés publiques, une par valeur.
#[derive(Clone)]
pub struct PublicKeys(BTreeMap<u64, PublicKey>);

impl PublicKeys {
    pub fn from_infos(infos: &[KeyInfo]) -> Result<Self, Error> {
        let mut keys = BTreeMap::new();
        for k in infos {
            if !DENOMS_CENTS.contains(&k.d) {
                return Err(err(format!("valeur inconnue : {}", k.d)));
            }
            let pk = PublicKey::from_der(&unb64(&k.pk, "clé publique")?)
                .map_err(|_| err("clé publique invalide"))?;
            if keys.insert(k.d, pk).is_some() {
                return Err(err(format!("deux clés pour la valeur {}", k.d)));
            }
        }
        if keys.is_empty() {
            return Err(err("aucune clé"));
        }
        Ok(Self(keys))
    }

    pub fn infos(&self) -> Result<Vec<KeyInfo>, Error> {
        self.0
            .iter()
            .map(|(&d, pk)| {
                Ok(KeyInfo {
                    d,
                    pk: b64(&pk.to_der().map_err(|_| err("clé illisible"))?),
                })
            })
            .collect()
    }

    /// Empreinte du jeu de clés (SHA-256, hex), à comparer à l'empreinte publiée.
    pub fn fingerprint(&self) -> Result<String, Error> {
        let mut h = Sha256::new();
        h.update(b"mycel-credit-keys-v1");
        for (&d, pk) in &self.0 {
            let der = pk.to_der().map_err(|_| err("clé illisible"))?;
            h.update(d.to_be_bytes());
            h.update((der.len() as u64).to_be_bytes());
            h.update(&der);
        }
        Ok(hex::encode(h.finalize()))
    }

    pub fn denoms(&self) -> impl Iterator<Item = u64> + '_ {
        self.0.keys().copied()
    }

    /// Vérifie un jeton et renvoie son identifiant de dépense.
    pub fn verify(&self, t: &Token) -> Result<[u8; 32], Error> {
        let pk = self
            .0
            .get(&t.d)
            .ok_or_else(|| err(format!("valeur inconnue : {}", t.d)))?;
        let msg = unb64(&t.m, "message")?;
        if msg.len() != MSG_LEN {
            return Err(err("message de taille inattendue"));
        }
        let r: [u8; 32] = unb64(&t.r, "aléa")?
            .try_into()
            .map_err(|_| err("aléa de taille inattendue"))?;
        let sig = Signature::new(unb64(&t.s, "signature")?);
        pk.verify(&sig, Some(MessageRandomizer::new(r)), &msg)
            .map_err(|_| err("signature invalide"))?;
        Ok(spent_id(t.d, &msg))
    }
}

/// Clés secrètes de la passerelle, une par valeur.
pub struct SecretKeys(BTreeMap<u64, SecretKey>);

impl SecretKeys {
    /// Crée une clé par valeur. Lent (quelques secondes pour toutes les valeurs).
    pub fn generate(denoms: &[u64]) -> Result<Self, Error> {
        let mut keys = BTreeMap::new();
        for &d in denoms {
            if !DENOMS_CENTS.contains(&d) {
                return Err(err(format!("valeur inconnue : {d}")));
            }
            let kp = KeyPair::generate(&mut DefaultRng, KEY_BITS)
                .map_err(|_| err("génération de clé impossible"))?;
            keys.insert(d, kp.sk);
        }
        Ok(Self(keys))
    }

    /// Format de stockage : une ligne `valeur:clé secrète DER en base64url` par valeur.
    pub fn to_text(&self) -> Result<String, Error> {
        let mut out = String::new();
        for (&d, sk) in &self.0 {
            let der = sk.to_der().map_err(|_| err("clé illisible"))?;
            out.push_str(&format!("{d}:{}\n", b64(&der)));
        }
        Ok(out)
    }

    pub fn from_text(text: &str) -> Result<Self, Error> {
        let mut keys = BTreeMap::new();
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let (d, k) = line.split_once(':').ok_or_else(|| err("ligne illisible"))?;
            let d: u64 = d.parse().map_err(|_| err("valeur illisible"))?;
            if !DENOMS_CENTS.contains(&d) {
                return Err(err(format!("valeur inconnue : {d}")));
            }
            let der = B64.decode(k).map_err(|_| err("clé illisible"))?;
            let sk = SecretKey::from_der(&der).map_err(|_| err("clé secrète invalide"))?;
            keys.insert(d, sk);
        }
        if keys.is_empty() {
            return Err(err("aucune clé"));
        }
        Ok(Self(keys))
    }

    pub fn public(&self) -> Result<PublicKeys, Error> {
        self.0
            .iter()
            .map(|(&d, sk)| Ok((d, sk.public_key().map_err(|_| err("clé illisible"))?)))
            .collect::<Result<_, _>>()
            .map(PublicKeys)
    }

    pub fn has(&self, d: u64) -> bool {
        self.0.contains_key(&d)
    }

    /// Signe un message aveuglé. La passerelle ne voit pas le jeton qui en sortira.
    pub fn sign(&self, req: &BlindRequest) -> Result<String, Error> {
        let sk = self
            .0
            .get(&req.d)
            .ok_or_else(|| err(format!("valeur inconnue : {}", req.d)))?;
        let blind = unb64(&req.b, "message aveuglé")?;
        if blind.len() != KEY_BITS / 8 {
            return Err(err("message aveuglé de taille inattendue"));
        }
        let sig = sk
            .blind_sign(&blind)
            .map_err(|_| err("signature impossible"))?;
        Ok(b64(sig.as_ref()))
    }
}

/// Jeton en préparation chez le client. Il contient le secret d'aveuglement, qui ne quitte
/// jamais le client : on l'enregistre **avant** d'envoyer la demande, pour pouvoir finir le
/// retrait même si la réponse se perd (le compte est déjà débité).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    pub d: u64,
    /// Message du futur jeton.
    pub m: String,
    /// Aléa de préparation du message.
    pub r: String,
    /// Secret d'aveuglement.
    pub k: String,
    /// Message aveuglé envoyé à la passerelle.
    pub b: String,
}

impl Pending {
    fn blinding(&self) -> Result<(Vec<u8>, BlindingResult), Error> {
        let msg = unb64(&self.m, "message")?;
        let r: [u8; 32] = unb64(&self.r, "aléa")?
            .try_into()
            .map_err(|_| err("aléa de taille inattendue"))?;
        Ok((
            msg,
            BlindingResult {
                blind_message: BlindMessage::new(unb64(&self.b, "message aveuglé")?),
                secret: Secret::new(unb64(&self.k, "secret")?),
                msg_randomizer: Some(MessageRandomizer::new(r)),
            },
        ))
    }
}

/// Client : prépare les demandes de signature pour `cents` centimes.
pub fn prepare(keys: &PublicKeys, cents: u64) -> Result<(Vec<Pending>, Vec<BlindRequest>), Error> {
    let denoms = split_cents(cents);
    if denoms.is_empty() {
        return Err(err("montant nul"));
    }
    if denoms.len() > MAX_TOKENS_PER_REQUEST {
        return Err(err("trop de jetons pour un seul retrait"));
    }
    let mut pending = Vec::with_capacity(denoms.len());
    let mut reqs = Vec::with_capacity(denoms.len());
    for d in denoms {
        let pk = keys
            .0
            .get(&d)
            .ok_or_else(|| err(format!("pas de clé pour la valeur {d}")))?;
        let mut msg = [0u8; MSG_LEN];
        getrandom::fill(&mut msg).map_err(|_| err("aléa indisponible"))?;
        let blinding = pk
            .blind(&mut DefaultRng, msg)
            .map_err(|_| err("aveuglement impossible"))?;
        let r = blinding.msg_randomizer.ok_or_else(|| err("aléa absent"))?;
        reqs.push(BlindRequest {
            d,
            b: b64(blinding.blind_message.as_ref()),
        });
        pending.push(Pending {
            d,
            m: b64(&msg),
            r: b64(r.as_ref()),
            k: b64(blinding.secret.as_ref()),
            b: b64(blinding.blind_message.as_ref()),
        });
    }
    Ok((pending, reqs))
}

/// Client : retire le cache des signatures reçues et vérifie chaque jeton obtenu.
pub fn finish(
    keys: &PublicKeys,
    pending: Vec<Pending>,
    sigs: &[String],
) -> Result<Vec<Token>, Error> {
    if sigs.len() != pending.len() {
        return Err(err("nombre de signatures inattendu"));
    }
    pending
        .into_iter()
        .zip(sigs)
        .map(|(p, s)| {
            let pk = keys.0.get(&p.d).ok_or_else(|| err("clé disparue"))?;
            let blind_sig = BlindSignature::new(unb64(s, "signature aveugle")?);
            let (msg, blinding) = p.blinding()?;
            let sig = pk
                .finalize(&blind_sig, &blinding, &msg)
                .map_err(|_| err("signature reçue invalide"))?;
            Ok(Token {
                d: p.d,
                m: p.m,
                r: p.r,
                s: b64(sig.as_ref()),
            })
        })
        .collect()
}

/// Total d'une liste de jetons, en centimes.
pub fn total_cents(tokens: &[Token]) -> u64 {
    tokens.iter().map(|t| t.d).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_split_into_powers_of_two() {
        assert_eq!(split_cents(2000), vec![1024, 512, 256, 128, 64, 16]);
        assert_eq!(split_cents(1).len(), 1);
        assert_eq!(split_cents(0), Vec::<u64>::new());
        assert_eq!(split_cents(2000).iter().sum::<u64>(), 2000);
        // Au-delà de la plus grosse valeur, elle se répète.
        assert_eq!(split_cents(200_000)[..3], [65_536, 65_536, 65_536]);
        assert_eq!(split_cents(200_000).iter().sum::<u64>(), 200_000);
    }

    #[test]
    fn issue_and_spend_without_linking() {
        let sk = SecretKeys::generate(&[16, 64]).unwrap();
        let pk = sk.public().unwrap();
        // La passerelle publie ses clés ; le client les relit.
        let client_keys = PublicKeys::from_infos(&pk.infos().unwrap()).unwrap();
        assert_eq!(
            client_keys.fingerprint().unwrap(),
            pk.fingerprint().unwrap()
        );

        let (pending, reqs) = prepare(&client_keys, 80).unwrap();
        assert_eq!(reqs.iter().map(|r| r.d).collect::<Vec<_>>(), [64, 16]);
        let sigs: Vec<String> = reqs.iter().map(|r| sk.sign(r).unwrap()).collect();
        let tokens = finish(&client_keys, pending, &sigs).unwrap();
        assert_eq!(total_cents(&tokens), 80);

        // Le jeton n'apparaît nulle part dans ce que la passerelle a vu.
        for t in &tokens {
            assert!(reqs.iter().all(|r| r.b != t.m));
            assert!(!sigs.contains(&t.s));
        }
        let ids: Vec<_> = tokens.iter().map(|t| pk.verify(t).unwrap()).collect();
        assert_ne!(ids[0], ids[1]);
    }

    #[test]
    fn forged_or_altered_tokens_are_refused() {
        let sk = SecretKeys::generate(&[16, 64]).unwrap();
        let pk = sk.public().unwrap();
        let (pending, reqs) = prepare(&pk, 16).unwrap();
        let sigs: Vec<String> = reqs.iter().map(|r| sk.sign(r).unwrap()).collect();
        let t = finish(&pk, pending, &sigs).unwrap().remove(0);
        assert!(pk.verify(&t).is_ok());
        // Valeur gonflée : la signature d'une clé à 16 ¢ ne vaut rien pour 64 ¢.
        assert!(pk.verify(&Token { d: 64, ..t.clone() }).is_err());
        // Autre message.
        let mut other = t.clone();
        other.m = b64(&[7u8; 32]);
        assert!(pk.verify(&other).is_err());
        // Signature d'une autre passerelle.
        let sk2 = SecretKeys::generate(&[16]).unwrap();
        let pk2 = sk2.public().unwrap();
        let (p2, r2) = prepare(&pk2, 16).unwrap();
        let s2: Vec<String> = r2.iter().map(|r| sk2.sign(r).unwrap()).collect();
        let foreign = finish(&pk2, p2, &s2).unwrap().remove(0);
        assert!(pk.verify(&foreign).is_err());
        // Une signature reçue fausse est détectée par le client.
        let (p3, _) = prepare(&pk, 16).unwrap();
        assert!(finish(&pk, p3, &sigs).is_err());
    }

    #[test]
    fn a_saved_withdrawal_can_be_finished_later() {
        let sk = SecretKeys::generate(&[16]).unwrap();
        let pk = sk.public().unwrap();
        let (pending, reqs) = prepare(&pk, 16).unwrap();
        // Enregistré avant l'envoi, relu après une coupure : seuls les champs texte comptent.
        let saved = pending.clone();
        drop(pending);
        let sigs: Vec<String> = reqs.iter().map(|r| sk.sign(r).unwrap()).collect();
        let tokens = finish(&pk, saved, &sigs).unwrap();
        assert_eq!(total_cents(&tokens), 16);
        assert!(tokens.iter().all(|t| pk.verify(t).is_ok()));
    }

    #[test]
    fn secret_keys_round_trip() {
        let sk = SecretKeys::generate(&[1]).unwrap();
        let again = SecretKeys::from_text(&sk.to_text().unwrap()).unwrap();
        assert_eq!(
            again.public().unwrap().fingerprint().unwrap(),
            sk.public().unwrap().fingerprint().unwrap()
        );
        assert!(SecretKeys::from_text("3:abc").is_err());
    }
}
