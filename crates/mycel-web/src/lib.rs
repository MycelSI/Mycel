//! Mycel dans le navigateur : le cœur Rust (vérification des enclaves, chiffrement de bout en
//! bout, crédits anonymes) exposé à l'application web en WebAssembly.
//!
//! **Comptes.** Ni email ni mot de passe. L'utilisateur connecte son wallet EVM (Rabby, Phantom,
//! MetaMask…) et signe [`WALLET_MESSAGE`] : la signature, toujours la même pour un wallet donné,
//! sert de secret, et l'adresse du wallet n'est jamais envoyée à Mycel. Sans wallet, une phrase
//! de 12 mots (BIP-39) tirée dans le navigateur joue le même rôle. Chaque compte est un jeton
//! dérivé de ce secret (HKDF-SHA256), pour un usage et un numéro donnés : le compte qui paie
//! (`pay`) n'est jamais celui qui discute (`chat`), et l'application peut changer de compte de
//! discussion en passant au numéro suivant.
//!
//! Les fonctions sans réseau (phrase, dérivation) sont du Rust ordinaire, testé sur PC ; la
//! liaison JavaScript n'est compilée que pour le navigateur.

use hkdf::Hkdf;
use sha2::Sha256;

/// Usages d'un compte dérivé de la phrase.
pub const PURPOSES: [&str; 2] = ["pay", "chat"];

/// Nouvelle phrase de récupération : 12 mots anglais (128 bits d'aléa).
pub fn new_phrase() -> Result<String, String> {
    let mut entropy = [0u8; 16];
    getrandom::fill(&mut entropy).map_err(|_| "aléa indisponible".to_string())?;
    let m = bip39::Mnemonic::from_entropy(&entropy).map_err(|e| e.to_string())?;
    Ok(m.to_string())
}

/// Vérifie une phrase (mots connus, somme de contrôle) et la remet en forme.
pub fn normalize_phrase(phrase: &str) -> Result<String, String> {
    let words = phrase
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let m = bip39::Mnemonic::parse_normalized(&words)
        .map_err(|_| "phrase invalide : vérifie chaque mot".to_string())?;
    if m.word_count() != 12 {
        return Err("la phrase doit compter 12 mots".into());
    }
    Ok(m.to_string())
}

/// Jeton d'un compte (64 caractères hex) : `purpose` (`pay` ou `chat`) et `index`.
pub fn derive_account(phrase: &str, purpose: &str, index: u32) -> Result<String, String> {
    let phrase = normalize_phrase(phrase)?;
    let m = bip39::Mnemonic::parse_normalized(&phrase).map_err(|e| e.to_string())?;
    expand(b"mycel-account-v1", &m.to_seed(""), purpose, index)
}

fn expand(salt: &[u8], ikm: &[u8], purpose: &str, index: u32) -> Result<String, String> {
    if !PURPOSES.contains(&purpose) {
        return Err(format!("usage inconnu : {purpose}"));
    }
    let hk = Hkdf::<Sha256>::new(Some(salt), ikm);
    let mut out = [0u8; 32];
    hk.expand(format!("{purpose}/{index}").as_bytes(), &mut out)
        .map_err(|_| "dérivation impossible".to_string())?;
    Ok(hex::encode(out))
}

/// Message que le wallet signe pour ouvrir le compte. **Il ne doit jamais changer** : la même
/// signature redonne les mêmes comptes, sur n'importe quel appareil. Il nomme Mycel et son
/// domaine pour qu'un site pirate qui le demanderait soit repérable (les wallets affichent le
/// site demandeur).
pub const WALLET_MESSAGE: &str = "Mycel account key

Sign to open your Mycel account on app.mycels.xyz.
This is not a transaction and costs nothing.
Your wallet address is never sent to Mycel.

Only sign this message on https://app.mycels.xyz

Version: 1";

/// Partie stable d'une signature `personal_sign` (`0x` + 65 octets hex) : `r ‖ s`. L'octet `v`
/// est ignoré, car les wallets l'écrivent tantôt 0/1, tantôt 27/28.
fn signature_key(sig_hex: &str) -> Result<[u8; 64], String> {
    let raw = hex::decode(sig_hex.trim().trim_start_matches("0x"))
        .map_err(|_| "signature illisible".to_string())?;
    if raw.len() != 65 {
        return Err("signature de taille inattendue (wallet non pris en charge ?)".into());
    }
    let rs: [u8; 64] = raw[..64].try_into().map_err(|_| "signature illisible")?;
    if rs[..32].iter().all(|&b| b == 0) || rs[32..].iter().all(|&b| b == 0) {
        return Err("signature invalide".into());
    }
    Ok(rs)
}

/// Jeton d'un compte dérivé de la signature de [`WALLET_MESSAGE`] par le wallet. L'adresse du
/// wallet n'intervient pas et n'est jamais envoyée : la signature, déterministe (RFC 6979), sert
/// de secret.
pub fn derive_account_from_signature(
    sig_hex: &str,
    purpose: &str,
    index: u32,
) -> Result<String, String> {
    expand(b"mycel-wallet-v1", &signature_key(sig_hex)?, purpose, index)
}

/// Deux signatures du même message donnent-elles la même clé ? Vérifié à la création du
/// compte : un wallet non déterministe (certains wallets de contrat) ne retrouverait jamais
/// ses comptes.
pub fn same_wallet_key(sig_a: &str, sig_b: &str) -> Result<bool, String> {
    Ok(signature_key(sig_a)? == signature_key(sig_b)?)
}

#[cfg(target_arch = "wasm32")]
mod js {
    use std::rc::Rc;

    use mycel_core::chutes::{AttestationReport, Client};
    use mycel_credits::{BlindRequest, KeyInfo, Pending, PublicKeys, Token};
    use wasm_bindgen::prelude::*;
    use wasm_bindgen_futures::future_to_promise;

    fn err(e: impl std::fmt::Display) -> JsValue {
        JsError::new(&e.to_string()).into()
    }

    fn to_js<T: serde::Serialize>(v: &T) -> Result<JsValue, JsValue> {
        v.serialize(&serde_wasm_bindgen::Serializer::json_compatible())
            .map_err(err)
    }

    fn from_js<T: serde::de::DeserializeOwned>(v: JsValue) -> Result<T, JsValue> {
        serde_wasm_bindgen::from_value(v).map_err(err)
    }

    /// Ce que l'application montre de la vérification : de quoi afficher le badge « vérifié »
    /// et le détail pour qui veut le lire.
    fn report_json(r: &AttestationReport) -> serde_json::Value {
        serde_json::json!({
            "instance_id": r.instance_id,
            "tcb_status": r.tcb_status,
            "mr_td": r.mr_td,
            "rtmrs": r.rtmrs,
            "key_possession_verified": r.key_possession_verified,
            "official_image": r.reference,
            "gpus": r.gpus.iter().map(|g| serde_json::json!({
                "name": g.name,
                "model": g.hwmodel,
                "driver": g.driver_version,
                "vbios": g.vbios_version,
            })).collect::<Vec<_>>(),
        })
    }

    #[wasm_bindgen(js_name = newPhrase)]
    pub fn new_phrase() -> Result<String, JsValue> {
        crate::new_phrase().map_err(err)
    }

    #[wasm_bindgen(js_name = normalizePhrase)]
    pub fn normalize_phrase(phrase: &str) -> Result<String, JsValue> {
        crate::normalize_phrase(phrase).map_err(err)
    }

    /// Message à faire signer par le wallet (`personal_sign`).
    #[wasm_bindgen(js_name = walletMessage)]
    pub fn wallet_message() -> String {
        crate::WALLET_MESSAGE.to_string()
    }

    #[wasm_bindgen(js_name = deriveAccountFromSignature)]
    pub fn derive_account_from_signature(
        sig: &str,
        purpose: &str,
        index: u32,
    ) -> Result<String, JsValue> {
        crate::derive_account_from_signature(sig, purpose, index).map_err(err)
    }

    #[wasm_bindgen(js_name = sameWalletKey)]
    pub fn same_wallet_key(a: &str, b: &str) -> Result<bool, JsValue> {
        crate::same_wallet_key(a, b).map_err(err)
    }

    #[wasm_bindgen(js_name = deriveAccount)]
    pub fn derive_account(phrase: &str, purpose: &str, index: u32) -> Result<String, JsValue> {
        crate::derive_account(phrase, purpose, index).map_err(err)
    }

    /// Crédits anonymes : prépare un retrait de `cents` centimes avec les clés publiées.
    /// Renvoie `{ fingerprint, pending, blinded }` ; `pending` contient les secrets d'aveuglement,
    /// à garder sur l'appareil jusqu'à la fin du retrait.
    #[wasm_bindgen(js_name = prepareWithdrawal)]
    pub fn prepare_withdrawal(keys: JsValue, cents: u32) -> Result<JsValue, JsValue> {
        let infos: Vec<KeyInfo> = from_js(keys)?;
        let pk = PublicKeys::from_infos(&infos).map_err(err)?;
        let (pending, blinded) = mycel_credits::prepare(&pk, u64::from(cents)).map_err(err)?;
        to_js(&serde_json::json!({
            "fingerprint": pk.fingerprint().map_err(err)?,
            "pending": pending,
            "blinded": blinded,
        }))
    }

    /// Crédits anonymes : retire l'aveuglement des signatures reçues. Renvoie les jetons.
    #[wasm_bindgen(js_name = finishWithdrawal)]
    pub fn finish_withdrawal(
        keys: JsValue,
        pending: JsValue,
        sigs: JsValue,
    ) -> Result<JsValue, JsValue> {
        let infos: Vec<KeyInfo> = from_js(keys)?;
        let pk = PublicKeys::from_infos(&infos).map_err(err)?;
        let pending: Vec<Pending> = from_js(pending)?;
        let sigs: Vec<String> = from_js(sigs)?;
        let tokens = mycel_credits::finish(&pk, pending, &sigs).map_err(err)?;
        to_js(&tokens)
    }

    /// Empreinte d'un jeu de clés publiées (à comparer à l'empreinte publique).
    #[wasm_bindgen(js_name = keysFingerprint)]
    pub fn keys_fingerprint(keys: JsValue) -> Result<String, JsValue> {
        let infos: Vec<KeyInfo> = from_js(keys)?;
        PublicKeys::from_infos(&infos)
            .and_then(|pk| pk.fingerprint())
            .map_err(err)
    }

    /// Client de la passerelle, au nom d'un compte.
    #[wasm_bindgen]
    pub struct MycelClient {
        inner: Rc<Client>,
    }

    #[wasm_bindgen]
    impl MycelClient {
        #[wasm_bindgen(constructor)]
        pub fn new(gateway: &str, token: &str) -> Result<MycelClient, JsValue> {
            Ok(Self {
                inner: Rc::new(Client::with_gateway(gateway, token).map_err(err)?),
            })
        }

        /// Modèles en enclave (identifiant, contexte).
        pub fn models(&self) -> js_sys::Promise {
            let c = self.inner.clone();
            future_to_promise(async move {
                let models = c.confidential_models().await.map_err(err)?;
                to_js(
                    &models
                        .iter()
                        .map(
                            |m| serde_json::json!({"id": m.id, "context_length": m.context_length}),
                        )
                        .collect::<Vec<_>>(),
                )
            })
        }

        /// Discussion chiffrée de bout en bout : vérifie les machines qui servent le modèle,
        /// chiffre pour l'une d'elles, et appelle `on_text(morceau)` au fil de la réponse.
        /// Renvoie le compte rendu : vérification, usage, solde restant.
        pub fn chat(
            &self,
            model: String,
            messages: JsValue,
            max_tokens: u32,
            on_text: js_sys::Function,
        ) -> js_sys::Promise {
            let c = self.inner.clone();
            future_to_promise(async move {
                let messages: serde_json::Value = from_js(messages)?;
                let reply = c
                    .secure_chat_stream(&model, messages, max_tokens, |t| {
                        let _ = on_text.call1(&JsValue::NULL, &JsValue::from_str(t));
                    })
                    .await
                    .map_err(err)?;
                to_js(&serde_json::json!({
                    "model": reply.model.id,
                    "verified": reply.instances_verified,
                    "total": reply.instances_total,
                    "attestation": report_json(&reply.attestation),
                    "freshness": reply.freshness.as_ref().map(|f| serde_json::json!({
                        "drand_round": f.round,
                        "age_secs": f.age_secs,
                    })),
                    "usage": reply.usage,
                    "balance": reply.balance.map(|b| serde_json::json!({
                        "balance_usd": b.balance_usd,
                        "low": b.low,
                    })),
                }))
            })
        }

        /// Vérifie à l'avance les machines d'un modèle (pendant que l'utilisateur écrit), pour
        /// que l'envoi parte sans attendre Intel et NVIDIA. Rien n'est envoyé au modèle.
        pub fn prepare(&self, model: String) -> js_sys::Promise {
            let c = self.inner.clone();
            future_to_promise(async move {
                let (verified, total) = c.prepare(&model).await.map_err(err)?;
                to_js(&serde_json::json!({ "verified": verified, "total": total }))
            })
        }

        /// Solde du compte.
        pub fn balance(&self) -> js_sys::Promise {
            let c = self.inner.clone();
            future_to_promise(async move {
                let b = c.balance().await.map_err(err)?;
                to_js(&serde_json::json!({"balance_usd": b.balance_usd, "low": b.low}))
            })
        }

        /// Devis de recharge : adresse unique et montant exact (ZEC et XMR : adresse d'échange).
        #[wasm_bindgen(js_name = depositQuote)]
        pub fn deposit_quote(
            &self,
            method: String,
            credit_usd: f64,
            refund: Option<String>,
        ) -> js_sys::Promise {
            let c = self.inner.clone();
            future_to_promise(async move {
                let q = c
                    .deposit_quote(&method, credit_usd, refund.as_deref())
                    .await
                    .map_err(err)?;
                to_js(&q)
            })
        }

        /// État d'une recharge.
        #[wasm_bindgen(js_name = depositStatus)]
        pub fn deposit_status(&self, invoice: String) -> js_sys::Promise {
            let c = self.inner.clone();
            future_to_promise(async move {
                to_js(&c.deposit_quote_status(&invoice).await.map_err(err)?)
            })
        }

        /// Clés des crédits anonymes publiées par la passerelle (`[{d, pk}]`) et leur empreinte,
        /// recalculée ici.
        #[wasm_bindgen(js_name = creditKeys)]
        pub fn credit_keys(&self) -> js_sys::Promise {
            let c = self.inner.clone();
            future_to_promise(async move {
                let (keys, fp) = c.credit_keys().await.map_err(err)?;
                to_js(&serde_json::json!({"keys": keys.infos().map_err(err)?, "fingerprint": fp}))
            })
        }

        /// Retrait de crédits : envoie les messages aveuglés, renvoie les signatures aveugles.
        #[wasm_bindgen(js_name = creditsIssue)]
        pub fn credits_issue(&self, request_id: String, blinded: JsValue) -> js_sys::Promise {
            let c = self.inner.clone();
            future_to_promise(async move {
                let blinded: Vec<BlindRequest> = from_js(blinded)?;
                to_js(&c.credits_issue(&request_id, &blinded).await.map_err(err)?)
            })
        }

        /// Solde, usage, prochain essai gratuit.
        pub fn usage(&self) -> js_sys::Promise {
            let c = self.inner.clone();
            future_to_promise(async move { to_js(&c.usage().await.map_err(err)?) })
        }

        /// Essai gratuit (compte créé au besoin).
        #[wasm_bindgen(js_name = claimFree)]
        pub fn claim_free(&self) -> js_sys::Promise {
            let c = self.inner.clone();
            future_to_promise(async move { to_js(&c.claim_free().await.map_err(err)?) })
        }

        #[wasm_bindgen(js_name = apiKeys)]
        pub fn api_keys(&self) -> js_sys::Promise {
            let c = self.inner.clone();
            future_to_promise(async move { to_js(&c.api_keys().await.map_err(err)?) })
        }

        #[wasm_bindgen(js_name = createApiKey)]
        pub fn create_api_key(&self, label: String) -> js_sys::Promise {
            let c = self.inner.clone();
            future_to_promise(async move { to_js(&c.create_api_key(&label).await.map_err(err)?) })
        }

        #[wasm_bindgen(js_name = revokeApiKey)]
        pub fn revoke_api_key(&self, id: String) -> js_sys::Promise {
            let c = self.inner.clone();
            future_to_promise(async move { to_js(&c.revoke_api_key(&id).await.map_err(err)?) })
        }

        /// Supprime le compte de ce client (le solde restant est perdu).
        #[wasm_bindgen(js_name = deleteAccount)]
        pub fn delete_account(&self) -> js_sys::Promise {
            let c = self.inner.clone();
            future_to_promise(async move { to_js(&c.delete_account().await.map_err(err)?) })
        }

        /// Dépôt de jetons sur le compte de ce client (en général un compte de discussion).
        #[wasm_bindgen(js_name = creditsRedeem)]
        pub fn credits_redeem(&self, bearer: String, tokens: JsValue) -> js_sys::Promise {
            let c = self.inner.clone();
            future_to_promise(async move {
                let tokens: Vec<Token> = from_js(tokens)?;
                to_js(&c.credits_redeem(&bearer, &tokens).await.map_err(err)?)
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHRASE: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    #[test]
    fn phrases_are_twelve_valid_words() {
        let p = new_phrase().unwrap();
        assert_eq!(p.split(' ').count(), 12);
        assert_eq!(normalize_phrase(&p).unwrap(), p);
        assert_ne!(new_phrase().unwrap(), p);
        // Espaces et majuscules tolérés ; un mot faux ou une mauvaise somme de contrôle, non.
        assert!(normalize_phrase(&format!("  {}  ", PHRASE.to_uppercase())).is_ok());
        assert!(normalize_phrase(&PHRASE.replace("about", "abandon")).is_err());
        assert!(normalize_phrase("hello world").is_err());
    }

    #[test]
    fn wallet_signatures_open_stable_accounts() {
        // Signature fictive : r = 0x11…, s = 0x22…, v = 0x1b (27).
        let sig = format!("0x{}{}1b", "11".repeat(32), "22".repeat(32));
        let pay = derive_account_from_signature(&sig, "pay", 0).unwrap();
        assert_eq!(pay, derive_account_from_signature(&sig, "pay", 0).unwrap());
        // `v` écrit 0/1 au lieu de 27/28 : même compte.
        let sig_v0 = format!("{}00", &sig[..sig.len() - 2]);
        assert_eq!(
            pay,
            derive_account_from_signature(&sig_v0, "pay", 0).unwrap()
        );
        assert!(same_wallet_key(&sig, &sig_v0).unwrap());
        // Autre signature, autre compte ; et jamais le même compte qu'avec une phrase.
        let other = format!("0x{}{}1c", "11".repeat(32), "23".repeat(32));
        assert!(!same_wallet_key(&sig, &other).unwrap());
        assert_ne!(
            pay,
            derive_account_from_signature(&other, "pay", 0).unwrap()
        );
        assert_ne!(pay, derive_account_from_signature(&sig, "chat", 0).unwrap());
        // Tailles et valeurs invalides refusées.
        assert!(derive_account_from_signature("0x1234", "pay", 0).is_err());
        assert!(
            derive_account_from_signature(&format!("0x{}1b", "00".repeat(64)), "pay", 0).is_err()
        );
        // Vecteur fixe : changer la dérivation ferait perdre leurs comptes aux utilisateurs.
        assert_eq!(
            pay,
            "66a46ed06eb1aa6bd159f87d7a62189d37289a1fe03b6d013add6e04026412b6"
        );
    }

    #[test]
    fn the_wallet_message_never_changes() {
        // Un seul caractère changé donnerait une autre signature, donc d'autres comptes.
        use sha2::Digest;
        assert_eq!(
            hex::encode(sha2::Sha256::digest(WALLET_MESSAGE.as_bytes())),
            "b133960d12d183b14b36c1efdce5af962620bb90dbfa0857f821b212772517cb"
        );
    }

    #[test]
    fn accounts_are_stable_and_separate() {
        let pay = derive_account(PHRASE, "pay", 0).unwrap();
        let chat0 = derive_account(PHRASE, "chat", 0).unwrap();
        let chat1 = derive_account(PHRASE, "chat", 1).unwrap();
        assert_eq!(pay.len(), 64);
        assert_eq!(pay, derive_account(PHRASE, "pay", 0).unwrap());
        assert!(pay != chat0 && chat0 != chat1);
        assert!(derive_account(PHRASE, "other", 0).is_err());
        // Vecteur fixe : changer la dérivation ferait perdre leurs comptes aux utilisateurs.
        assert_eq!(
            pay,
            "6acd4400d2cf95bd28903965a396964705a81c8b409f6b4a0b284e87b0c0034f"
        );
        assert_eq!(
            chat0,
            "6ec1651fcaf115a423920b3b19369bb6ffa2dd53e2fda079c9a62dd873283efb"
        );
    }
}
