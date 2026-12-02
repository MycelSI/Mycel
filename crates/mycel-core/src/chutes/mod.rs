//! Client Chutes : liste des modèles, attestation TEE et inférence chiffrée de bout en bout.

pub mod attestation;
pub mod beacon;
pub mod e2ee;
pub mod gpu;
pub mod measurements;

use serde::Deserialize;

pub use attestation::AttestationReport;
pub use beacon::{Beacon, Freshness};

/// API de gestion et d'E2EE.
pub const API_BASE: &str = "https://api.chutes.ai";
/// API d'inférence (liste des modèles).
pub const LLM_BASE: &str = "https://llm.chutes.ai";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("requête HTTP : {0}")]
    Http(#[from] reqwest::Error),
    #[error("réponse {status} de {endpoint} : {body}")]
    Api {
        endpoint: String,
        status: u16,
        body: String,
    },
    #[error("JSON : {0}")]
    Json(#[from] serde_json::Error),
    #[error("chiffrement : {0}")]
    Crypto(String),
    #[error("attestation refusée : {0}")]
    Attestation(String),
    #[error("{0}")]
    Other(String),
}

/// Un modèle du catalogue `/v1/models`.
#[derive(Debug, Clone, Deserialize)]
pub struct Model {
    pub id: String,
    pub chute_id: String,
    /// Vrai si le modèle tourne dans un TEE (Intel TDX + GPU NVIDIA en mode confidentiel).
    #[serde(default)]
    pub confidential_compute: bool,
    #[serde(default)]
    pub context_length: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct E2eInstance {
    pub instance_id: String,
    /// Clé publique ML-KEM-768, en base64, générée dans le TEE.
    pub e2e_pubkey: String,
    /// Nonces d'invocation à usage unique.
    pub nonces: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct E2eInstances {
    pub instances: Vec<E2eInstance>,
    #[serde(default)]
    pub nonce_expires_in: Option<u64>,
    /// Preuve partagée des instances données, jointe par la passerelle quand elle l'a déjà
    /// (sinon : `/mycel/attestation`). Vérifiée ici comme l'autre : tour drand, signatures.
    #[serde(default)]
    pub shared_evidence: Option<SharedEvidence>,
}

/// Preuve d'attestation d'une instance.
#[derive(Debug, Clone, Deserialize)]
pub struct InstanceEvidence {
    pub instance_id: String,
    /// Quote Intel TDX, en base64.
    pub quote: String,
    #[serde(default)]
    pub gpu_evidence: Vec<serde_json::Value>,
    /// Certificat TLS du serveur, DER en base64.
    pub certificate: String,
    #[serde(default)]
    pub signature: Option<String>,
    #[serde(default)]
    pub attested_body: Option<String>,
    /// Collatéral Intel joint par la passerelle (signé par Intel, vérifié ici). Absent en accès
    /// direct, ou si la passerelle n'a pas pu le récupérer : on le demande alors à Phala.
    #[serde(default)]
    pub collateral: Option<serde_json::Value>,
    /// Attestation NVIDIA des GPU jointe par la passerelle (jetons signés par NVIDIA, vérifiés
    /// ici). Absente : on la demande nous-mêmes.
    #[serde(default)]
    pub nras: Option<gpu::NrasBundle>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ChuteEvidence {
    pub evidence: Vec<InstanceEvidence>,
    #[serde(default)]
    pub failed_instance_ids: Vec<String>,
}

/// Preuve partagée servie par la passerelle : un tour drand et la preuve Chutes obtenue avec
/// le nonce qui en dérive (voir [`beacon`]).
#[derive(Debug, Clone, Deserialize)]
pub struct SharedEvidence {
    pub beacon: Beacon,
    #[serde(flatten)]
    pub evidence: ChuteEvidence,
}

/// Résultat de l'attestation des instances d'un modèle.
pub struct Attestation {
    pub instances: E2eInstances,
    /// Pour chaque instance : le rapport, ou la raison du refus.
    pub results: Vec<(String, Result<AttestationReport, Error>)>,
    /// Fraîcheur prouvée par drand (via la passerelle). `None` en accès direct : le nonce a
    /// alors été tiré au hasard par ce client.
    pub freshness: Option<Freshness>,
}

/// Résultat d'un échange chiffré avec une instance attestée.
pub struct SecureReply {
    pub model: Model,
    pub attestation: AttestationReport,
    pub freshness: Option<Freshness>,
    /// Nombre d'instances attestées avec succès / proposées.
    pub instances_verified: usize,
    pub instances_total: usize,
    /// Réponse déchiffrée (format OpenAI chat completion).
    pub response: serde_json::Value,
}

/// Client Chutes. Il parle soit directement à Chutes (avec une clé API Chutes), soit à une
/// passerelle Mycel (avec un jeton Mycel), qui expose les mêmes chemins. Dans les deux cas,
/// l'attestation et le chiffrement se font ici, côté client.
pub struct Client {
    http: reqwest::Client,
    /// Clé API Chutes ou jeton de la passerelle.
    token: String,
    api_base: String,
    llm_base: String,
    /// Vrai si l'on passe par une passerelle Mycel (preuves partagées, fraîcheur drand).
    via_gateway: bool,
    /// Empreintes de référence des images Chutes, gardées une heure.
    references:
        std::sync::Mutex<Option<(web_time::Instant, std::sync::Arc<measurements::References>)>>,
    /// Preuves partagées de la passerelle, gardées deux minutes : elles ne changent que toutes
    /// les cinq minutes et pèsent plus d'un mégaoctet. Leur fraîcheur (drand) est revérifiée à
    /// chaque utilisation.
    shared_cache:
        std::sync::Mutex<std::collections::HashMap<String, (web_time::Instant, SharedEvidence)>>,
    /// Catalogue des modèles, gardé quelques minutes (il était relu à chaque message).
    models_cache: std::sync::Mutex<Option<(web_time::Instant, Vec<Model>)>>,
    /// Preuves déjà vérifiées, par empreinte de la preuve et de ce qu'elle doit lier. La preuve
    /// partagée de la passerelle ne change que toutes les quelques minutes : la revérifier à
    /// chaque message refaisait les mêmes appels à Intel (Phala) et à NVIDIA. La fraîcheur
    /// (drand) reste contrôlée à chaque message.
    verified_cache: std::sync::Mutex<
        std::collections::HashMap<[u8; 32], (web_time::Instant, attestation::AttestationReport)>,
    >,
}

/// Durée de conservation de la liste des empreintes de référence.
const REFERENCES_TTL: std::time::Duration = std::time::Duration::from_secs(3600);
/// Durée de conservation d'une preuve partagée côté client.
const SHARED_TTL: std::time::Duration = std::time::Duration::from_secs(120);
/// Durée de conservation du catalogue des modèles.
const MODELS_TTL: std::time::Duration = std::time::Duration::from_secs(300);
/// Durée de validité d'une vérification déjà faite (une preuve partagée vit 5 min).
const VERIFIED_TTL: std::time::Duration = std::time::Duration::from_secs(600);

/// Empreinte d'une preuve d'instance et de ce qu'elle doit lier (nonce, clé E2EE) : deux
/// entrées identiques donnent forcément le même verdict.
fn evidence_key(nonce_hex: &str, e2e_pubkey: &str, ev: &InstanceEvidence) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    for part in [
        nonce_hex,
        e2e_pubkey,
        &ev.instance_id,
        &ev.quote,
        &ev.certificate,
        ev.signature.as_deref().unwrap_or(""),
        ev.attested_body.as_deref().unwrap_or(""),
    ] {
        h.update((part.len() as u64).to_le_bytes());
        h.update(part.as_bytes());
    }
    h.update(serde_json::to_vec(&ev.gpu_evidence).unwrap_or_default());
    h.finalize().into()
}

/// Génère un nonce d'attestation : 32 octets aléatoires, en hex.
pub fn attestation_nonce() -> Result<String, Error> {
    let mut buf = [0u8; 32];
    getrandom::fill(&mut buf).map_err(|e| Error::Crypto(format!("aléa indisponible : {e}")))?;
    Ok(hex::encode(buf))
}

impl Client {
    /// Accès direct à Chutes avec une clé API Chutes.
    pub fn new(api_key: impl Into<String>) -> Result<Self, Error> {
        Self::build(api_key.into(), API_BASE.into(), LLM_BASE.into(), false)
    }

    /// Accès via une passerelle Mycel. La clé Chutes reste sur la passerelle.
    pub fn with_gateway(gateway_url: &str, token: impl Into<String>) -> Result<Self, Error> {
        let base = gateway_url.trim_end_matches('/').to_string();
        Self::build(token.into(), base.clone(), base, true)
    }

    fn build(
        token: String,
        api_base: String,
        llm_base: String,
        via_gateway: bool,
    ) -> Result<Self, Error> {
        // Dans le navigateur, c'est lui qui gère les connexions, les délais et l'agent.
        #[cfg(not(target_arch = "wasm32"))]
        let http = reqwest::Client::builder()
            .user_agent(concat!("mycel/", env!("CARGO_PKG_VERSION")))
            .timeout(std::time::Duration::from_secs(180))
            // Les serveurs HTTP ferment une connexion inactive au bout de 30 s environ. Entre la
            // preuve et l'envoi, la vérification de l'attestation peut prendre presque autant :
            // réutiliser cette connexion ferait échouer l'envoi (« error sending request »).
            .pool_idle_timeout(std::time::Duration::from_secs(10))
            .build()?;
        #[cfg(target_arch = "wasm32")]
        let http = reqwest::Client::builder().build()?;
        Ok(Self {
            http,
            token,
            api_base,
            llm_base,
            via_gateway,
            references: std::sync::Mutex::new(None),
            models_cache: std::sync::Mutex::new(None),
            shared_cache: std::sync::Mutex::new(std::collections::HashMap::new()),
            verified_cache: std::sync::Mutex::new(std::collections::HashMap::new()),
        })
    }

    /// Où envoyer la preuve GPU : le relais de la passerelle si l'on en passe par une, sinon
    /// NRAS directement.
    fn nras_url(&self) -> String {
        if self.via_gateway {
            format!("{}/mycel/nras/gpu", self.api_base)
        } else {
            gpu::NRAS_GPU_URL.to_string()
        }
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: String) -> Result<T, Error> {
        let resp = self.http.get(&url).bearer_auth(&self.token).send().await?;
        let status = resp.status();
        let body = resp.bytes().await?;
        if !status.is_success() {
            return Err(Error::Api {
                endpoint: url,
                status: status.as_u16(),
                body: String::from_utf8_lossy(&body).into_owned(),
            });
        }
        Ok(serde_json::from_slice(&body)?)
    }

    /// Catalogue complet des modèles.
    pub async fn models(&self) -> Result<Vec<Model>, Error> {
        #[derive(Deserialize)]
        struct List {
            data: Vec<Model>,
        }
        if let Ok(cache) = self.models_cache.lock()
            && let Some((at, models)) = cache.as_ref()
            && at.elapsed() < MODELS_TTL
        {
            return Ok(models.clone());
        }
        let list: List = self
            .get_json(format!("{}/v1/models", self.llm_base))
            .await?;
        if let Ok(mut cache) = self.models_cache.lock() {
            *cache = Some((web_time::Instant::now(), list.data.clone()));
        }
        Ok(list.data)
    }

    /// Modèles qui tournent dans un TEE.
    pub async fn confidential_models(&self) -> Result<Vec<Model>, Error> {
        Ok(self
            .models()
            .await?
            .into_iter()
            .filter(|m| m.confidential_compute)
            .collect())
    }

    /// Retrouve un modèle TEE par son nom.
    pub async fn resolve_confidential(&self, model: &str) -> Result<Model, Error> {
        let found = self
            .models()
            .await?
            .into_iter()
            .find(|m| m.id == model || m.chute_id == model)
            .ok_or_else(|| Error::Other(format!("modèle « {model} » introuvable")))?;
        if !found.confidential_compute {
            return Err(Error::Other(format!(
                "« {model} » ne tourne pas dans un TEE (confidential_compute = false)"
            )));
        }
        Ok(found)
    }

    pub async fn e2e_instances(&self, chute_id: &str) -> Result<E2eInstances, Error> {
        self.get_json(format!("{}/e2e/instances/{chute_id}", self.api_base))
            .await
    }

    pub async fn evidence(&self, chute_id: &str, nonce_hex: &str) -> Result<ChuteEvidence, Error> {
        self.get_json(format!(
            "{}/chutes/{chute_id}/evidence?nonce={nonce_hex}",
            self.api_base
        ))
        .await
    }

    /// Empreintes de référence, prises directement chez Chutes (jamais via la passerelle).
    pub async fn references(&self) -> std::sync::Arc<measurements::References> {
        if let Ok(cache) = self.references.lock()
            && let Some((at, refs)) = cache.as_ref()
            && at.elapsed() < REFERENCES_TTL
        {
            return refs.clone();
        }
        let refs = std::sync::Arc::new(measurements::References::load(&self.http).await);
        if let Ok(mut cache) = self.references.lock() {
            *cache = Some((web_time::Instant::now(), refs.clone()));
        }
        refs
    }

    /// Preuve partagée de la passerelle (une preuve par modèle, renouvelée toutes les
    /// quelques minutes).
    pub async fn shared_evidence(&self, chute_id: &str) -> Result<SharedEvidence, Error> {
        if let Ok(cache) = self.shared_cache.lock()
            && let Some((at, ev)) = cache.get(chute_id)
            && at.elapsed() < SHARED_TTL
        {
            return Ok(ev.clone());
        }
        let ev: SharedEvidence = self
            .get_json(format!("{}/mycel/attestation/{chute_id}", self.api_base))
            .await?;
        if let Ok(mut cache) = self.shared_cache.lock() {
            cache.insert(chute_id.to_string(), (web_time::Instant::now(), ev.clone()));
        }
        Ok(ev)
    }

    /// Atteste toutes les instances E2EE d'un modèle. Renvoie, pour chaque instance, l'attestation
    /// ou la raison du refus, plus les instances E2EE découvertes.
    ///
    /// En accès direct, le nonce est tiré au hasard ici. Via la passerelle, la preuve est
    /// partagée : son nonce doit dériver d'un tour drand récent, vérifié ici. Sinon, rien ne
    /// passe.
    pub async fn attest(&self, model: &Model) -> Result<Attestation, Error> {
        self.attest_inner(model, false).await
    }

    /// Comme [`Self::attest`], mais s'arrête dès qu'une instance munie de nonces a passé toutes
    /// les vérifications : l'envoi n'attend pas la plus lente (ou une qui échoue chez NVIDIA).
    /// Chaque instance retenue reste entièrement vérifiée ; seules les autres sont abandonnées.
    /// Attestation puis choix d'une instance. Si aucune ne convient, un seul nouvel essai avec
    /// des instances et une preuve neuves : Chutes renouvelle ses instances en permanence et ne
    /// prouve pas toujours toutes, une preuve gardée ici peut ne plus couvrir les instances
    /// proposées un instant plus tard.
    async fn select_instance(&self, model: &Model) -> Result<Selected, Error> {
        match choose_instance(self.attest_first(model).await?) {
            Ok(sel) => Ok(sel),
            Err(_) => {
                if let Ok(mut cache) = self.shared_cache.lock() {
                    cache.remove(&model.chute_id);
                }
                choose_instance(self.attest_first(model).await?)
            }
        }
    }

    async fn attest_first(&self, model: &Model) -> Result<Attestation, Error> {
        self.attest_inner(model, true).await
    }

    async fn attest_inner(&self, model: &Model, first_usable: bool) -> Result<Attestation, Error> {
        use futures_util::StreamExt;
        let (instances, nonce, evidence, freshness) = if self.via_gateway {
            // La passerelle joint la preuve des instances qu'elle donne : une seule requête. Sinon
            // (premier appel d'un modèle, ou ancienne passerelle), on la demande à part.
            let mut instances = self.e2e_instances(&model.chute_id).await?;
            let shared = match instances.shared_evidence.take() {
                Some(shared) => shared,
                None => self.shared_evidence(&model.chute_id).await?,
            };
            let fresh = shared.beacon.verify_now()?;
            (
                instances,
                fresh.nonce_hex.clone(),
                shared.evidence,
                Some(fresh),
            )
        } else {
            let instances = self.e2e_instances(&model.chute_id).await?;
            let nonce = attestation_nonce()?;
            let evidence = self.evidence(&model.chute_id, &nonce).await?;
            (instances, nonce, evidence, None)
        };

        let refs = self.references().await;
        // Les instances sont vérifiées en même temps : chacune attend Phala (collatéral Intel)
        // et NVIDIA, et les vérifier l'une après l'autre prenait plusieurs secondes de plus.
        let checks = instances.instances.iter().map(|inst| async {
            let outcome = match evidence
                .evidence
                .iter()
                .find(|e| e.instance_id == inst.instance_id)
            {
                // Matériel authentique, puis logiciel officiel : les deux sont exigés.
                Some(ev) => {
                    let key = evidence_key(&nonce, &inst.e2e_pubkey, ev);
                    let cached = self.verified_cache.lock().ok().and_then(|c| {
                        c.get(&key)
                            .filter(|(at, _)| at.elapsed() < VERIFIED_TTL)
                            .map(|(_, r)| r.clone())
                    });
                    match cached {
                        Some(report) => Ok(report),
                        None => attestation::verify_instance(
                            &self.http,
                            &self.nras_url(),
                            // Le relais de la passerelle est réservé aux comptes.
                            self.via_gateway.then_some(self.token.as_str()),
                            ev,
                            &nonce,
                            &inst.e2e_pubkey,
                        )
                        .await
                        .and_then(|mut report| {
                            report.reference = Some(refs.require(&report.mr_td, &report.rtmrs)?);
                            if let Ok(mut c) = self.verified_cache.lock() {
                                c.retain(|_, (at, _)| at.elapsed() < VERIFIED_TTL);
                                c.insert(key, (web_time::Instant::now(), report.clone()));
                            }
                            Ok(report)
                        }),
                    }
                }
                None if evidence.failed_instance_ids.contains(&inst.instance_id) => {
                    Err(Error::Attestation(
                        "Chutes n'a pas pu récupérer la preuve de cette instance".into(),
                    ))
                }
                None => Err(Error::Attestation(
                    "aucune preuve fournie pour cette instance".into(),
                )),
            };
            (inst.instance_id.clone(), outcome)
        });
        let mut pending: futures_util::stream::FuturesUnordered<_> = checks.collect();
        let mut results = Vec::new();
        while let Some((id, outcome)) = pending.next().await {
            let usable = first_usable
                && outcome.is_ok()
                && instances
                    .instances
                    .iter()
                    .any(|i| i.instance_id == id && !i.nonces.is_empty());
            results.push((id, outcome));
            if usable {
                break;
            }
        }
        drop(pending);
        Ok(Attestation {
            instances,
            results,
            freshness,
        })
    }

    /// Vérifie à l'avance les instances d'un modèle, sans rien envoyer : le message suivant
    /// trouve les preuves déjà vérifiées. Renvoie (instances vérifiées, proposées).
    pub async fn prepare(&self, model: &str) -> Result<(usize, usize), Error> {
        let model = self.resolve_confidential(model).await?;
        let att = self.attest(&model).await?;
        let ok = att.results.iter().filter(|(_, r)| r.is_ok()).count();
        Ok((ok, att.results.len()))
    }

    /// Envoie une requête chiffrée à une instance précise et déchiffre la réponse.
    pub async fn invoke_e2e(
        &self,
        chute_id: &str,
        instance: &E2eInstance,
        invoke_nonce: &str,
        path: &str,
        payload: &serde_json::Value,
    ) -> Result<serde_json::Value, Error> {
        let req = e2ee::encrypt_request(&instance.e2e_pubkey, payload)?;
        let url = format!("{}/e2e/invoke", self.api_base);
        let resp = self
            .http
            .post(&url)
            .bearer_auth(&self.token)
            .header("X-Chute-Id", chute_id)
            .header("X-Instance-Id", &instance.instance_id)
            .header("X-E2E-Nonce", invoke_nonce)
            .header("X-E2E-Stream", "false")
            .header("X-E2E-Path", path)
            .header("Content-Type", "application/octet-stream")
            .body(req.blob)
            .send()
            .await?;
        let status = resp.status();
        let body = resp.bytes().await?;
        if !status.is_success() {
            return Err(Error::Api {
                endpoint: url,
                status: status.as_u16(),
                body: String::from_utf8_lossy(&body).into_owned(),
            });
        }
        req.response_key.decrypt_response(&body)
    }

    /// Chat de bout en bout : atteste les instances, puis chiffre uniquement vers une instance
    /// dont l'attestation vient de passer. Rien n'est envoyé si aucune instance n'est attestée.
    pub async fn secure_chat(
        &self,
        model: &str,
        messages: serde_json::Value,
        max_tokens: u32,
    ) -> Result<SecureReply, Error> {
        let model = self.resolve_confidential(model).await?;
        let sel = self.select_instance(&model).await?;
        let payload = serde_json::json!({
            "model": model.id,
            "messages": messages,
            "max_tokens": max_tokens,
            "stream": false,
        });
        let response = self
            .invoke_e2e(
                &model.chute_id,
                &sel.instance,
                &sel.instance.nonces[0],
                "/v1/chat/completions",
                &payload,
            )
            .await?;

        Ok(SecureReply {
            model,
            attestation: sel.report,
            freshness: sel.freshness,
            instances_verified: sel.verified,
            instances_total: sel.total,
            response,
        })
    }

    /// Comme [`Self::secure_chat`], mais en streaming : `on_text` reçoit le texte déchiffré au
    /// fur et à mesure. L'usage (jetons consommés) est lu dans le dernier morceau déchiffré.
    pub async fn secure_chat_stream(
        &self,
        model: &str,
        messages: serde_json::Value,
        max_tokens: u32,
        mut on_text: impl FnMut(&str),
    ) -> Result<StreamReply, Error> {
        use futures_util::StreamExt;

        let model = self.resolve_confidential(model).await?;
        let sel = self.select_instance(&model).await?;
        let payload = serde_json::json!({
            "model": model.id,
            "messages": messages,
            "max_tokens": max_tokens,
            "stream": true,
            "stream_options": {"include_usage": true},
        });
        let req = e2ee::encrypt_request(&sel.instance.e2e_pubkey, &payload)?;
        let url = format!("{}/e2e/invoke", self.api_base);
        let resp = self
            .http
            .post(&url)
            .bearer_auth(&self.token)
            .header("X-Chute-Id", &model.chute_id)
            .header("X-Instance-Id", &sel.instance.instance_id)
            .header("X-E2E-Nonce", &sel.instance.nonces[0])
            .header("X-E2E-Stream", "true")
            .header("X-E2E-Path", "/v1/chat/completions")
            .header("Content-Type", "application/octet-stream")
            .body(req.blob)
            .send()
            .await?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.bytes().await.unwrap_or_default();
            return Err(Error::Api {
                endpoint: url,
                status: status.as_u16(),
                body: String::from_utf8_lossy(&body).into_owned(),
            });
        }

        let mut parser = StreamParser::new(req.response_key);
        let mut bytes = resp.bytes_stream();
        let mut buf = Vec::new();
        // Après `[DONE]`, on lit jusqu'à la fin : la passerelle y ajoute le solde restant.
        while let Some(chunk) = bytes.next().await {
            buf.extend_from_slice(&chunk?);
            while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = buf.drain(..=pos).collect();
                let line = String::from_utf8_lossy(&line);
                parser.feed(line.trim_end(), &mut on_text)?;
            }
        }
        // Dernière ligne sans retour à la ligne final.
        if !buf.is_empty() {
            parser.feed(String::from_utf8_lossy(&buf).trim_end(), &mut on_text)?;
        }
        // Connexion coupée avant la fin (ni raison de fin, ni usage, ni `[DONE]`) : la réponse est
        // incomplète. On ne la présente pas comme une réponse terminée.
        if !parser.finished {
            return Err(Error::Other("réponse interrompue avant la fin".into()));
        }

        Ok(StreamReply {
            model,
            attestation: sel.report,
            freshness: sel.freshness,
            instances_verified: sel.verified,
            instances_total: sel.total,
            text: parser.text,
            usage: parser.usage,
            balance: parser.balance,
        })
    }

    /// Empreinte du jeton d'accès, qui identifie le compte auprès de la passerelle.
    pub fn account_id(&self) -> [u8; 32] {
        use sha2::Digest as _;
        sha2::Sha256::digest(self.token.as_bytes()).into()
    }

    /// Solde du compte (passerelle seulement).
    pub async fn balance(&self) -> Result<BalanceNotice, Error> {
        let v: serde_json::Value = self
            .get_json(format!("{}/mycel/usage", self.api_base))
            .await?;
        Ok(BalanceNotice {
            balance_usd: v["balance_usd"].as_f64().unwrap_or(0.0),
            low: v["low"].as_bool().unwrap_or(false),
        })
    }

    /// Demande un devis de dépôt : montant exact et adresse neuve pour ce seul dépôt. À vérifier
    /// avec [`crate::wallet::check_quote`] avant de payer.
    pub async fn deposit_quote(
        &self,
        method: &str,
        credit_usd: f64,
        refund_address: Option<&str>,
    ) -> Result<serde_json::Value, Error> {
        let url = format!("{}/mycel/deposit/quote", self.api_base);
        let resp = self
            .http
            .post(&url)
            .bearer_auth(&self.token)
            .json(&serde_json::json!({
                "method": method,
                "credit_usd": credit_usd,
                "refund_address": refund_address,
            }))
            .send()
            .await?;
        let status = resp.status();
        let body = resp.bytes().await?;
        if !status.is_success() {
            return Err(Error::Api {
                endpoint: url,
                status: status.as_u16(),
                body: String::from_utf8_lossy(&body).into_owned(),
            });
        }
        Ok(serde_json::from_slice(&body)?)
    }

    async fn post_json(
        &self,
        url: String,
        bearer: &str,
        body: &serde_json::Value,
    ) -> Result<serde_json::Value, Error> {
        let resp = self
            .http
            .post(&url)
            .bearer_auth(bearer)
            .json(body)
            .send()
            .await?;
        let status = resp.status();
        let bytes = resp.bytes().await?;
        if !status.is_success() {
            return Err(Error::Api {
                endpoint: url,
                status: status.as_u16(),
                body: String::from_utf8_lossy(&bytes).into_owned(),
            });
        }
        Ok(serde_json::from_slice(&bytes)?)
    }

    /// Clés des crédits anonymes publiées par la passerelle, et leur empreinte (recalculée ici :
    /// celle annoncée par la passerelle n'est pas crue sur parole).
    pub async fn credit_keys(&self) -> Result<(mycel_credits::PublicKeys, String), Error> {
        #[derive(Deserialize)]
        struct Doc {
            keys: Vec<mycel_credits::KeyInfo>,
        }
        // Sans jeton d'accès : demander les clés ne doit révéler aucun compte (surtout juste
        // avant un dépôt sur un compte neuf).
        let url = format!("{}/mycel/credits/keys", self.api_base);
        let resp = self.http.get(&url).send().await?;
        let status = resp.status();
        let body = resp.bytes().await?;
        if !status.is_success() {
            return Err(Error::Api {
                endpoint: url,
                status: status.as_u16(),
                body: String::from_utf8_lossy(&body).into_owned(),
            });
        }
        let doc: Doc = serde_json::from_slice(&body)?;
        let keys = mycel_credits::PublicKeys::from_infos(&doc.keys)
            .map_err(|e| Error::Other(format!("clés des crédits : {e}")))?;
        let fp = keys
            .fingerprint()
            .map_err(|e| Error::Other(format!("clés des crédits : {e}")))?;
        Ok((keys, fp))
    }

    /// Retrait de crédits anonymes : renvoie les signatures aveugles, dans l'ordre des demandes.
    pub async fn credits_issue(
        &self,
        request_id: &str,
        blinded: &[mycel_credits::BlindRequest],
    ) -> Result<Vec<String>, Error> {
        let v = self
            .post_json(
                format!("{}/mycel/credits/issue", self.api_base),
                &self.token,
                &serde_json::json!({ "request_id": request_id, "blinded": blinded }),
            )
            .await?;
        serde_json::from_value(v["signatures"].clone()).map_err(Error::Json)
    }

    /// Dépôt de jetons sur le compte du jeton `bearer` (pas forcément celui de ce client : en
    /// général un compte neuf, pour que rien ne relie les deux).
    pub async fn credits_redeem(
        &self,
        bearer: &str,
        tokens: &[mycel_credits::Token],
    ) -> Result<serde_json::Value, Error> {
        self.post_json(
            format!("{}/mycel/credits/redeem", self.api_base),
            bearer,
            &serde_json::json!({ "tokens": tokens }),
        )
        .await
    }

    /// Solde et usage du compte, tels que la passerelle les donne (`balance_usd`,
    /// `free_next_at`…).
    pub async fn usage(&self) -> Result<serde_json::Value, Error> {
        self.get_json(format!("{}/mycel/usage", self.api_base))
            .await
    }

    /// Essai gratuit : complète le solde (compte créé au besoin), au plus toutes les 48 h.
    pub async fn claim_free(&self) -> Result<serde_json::Value, Error> {
        self.post_json(
            format!("{}/mycel/free", self.api_base),
            &self.token,
            &serde_json::json!({}),
        )
        .await
    }

    /// Clés d'API du compte.
    pub async fn api_keys(&self) -> Result<serde_json::Value, Error> {
        self.get_json(format!("{}/mycel/keys", self.api_base)).await
    }

    /// Nouvelle clé d'API (renvoyée une seule fois).
    pub async fn create_api_key(&self, label: &str) -> Result<serde_json::Value, Error> {
        self.post_json(
            format!("{}/mycel/keys", self.api_base),
            &self.token,
            &serde_json::json!({ "label": label }),
        )
        .await
    }

    pub async fn revoke_api_key(&self, id: &str) -> Result<serde_json::Value, Error> {
        self.post_json(
            format!("{}/mycel/keys/revoke", self.api_base),
            &self.token,
            &serde_json::json!({ "id": id }),
        )
        .await
    }

    /// Supprime le compte et ses clés ; le solde restant est perdu.
    pub async fn delete_account(&self) -> Result<serde_json::Value, Error> {
        self.post_json(
            format!("{}/mycel/account/delete", self.api_base),
            &self.token,
            &serde_json::json!({ "confirm": "DELETE" }),
        )
        .await
    }

    /// État d'un dépôt (`pending` ou `credited`) et solde du compte.
    pub async fn deposit_quote_status(&self, invoice: &str) -> Result<serde_json::Value, Error> {
        if !(invoice.len() == 32 && invoice.bytes().all(|b| b.is_ascii_hexdigit())) {
            return Err(Error::Other("identifiant de dépôt invalide".into()));
        }
        self.get_json(format!("{}/mycel/deposit/quote/{invoice}", self.api_base))
            .await
    }
}

/// Solde annoncé par la passerelle à la fin d'une réponse.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BalanceNotice {
    pub balance_usd: f64,
    /// Sous le seuil d'alerte de la passerelle : c'est le moment de recharger.
    pub low: bool,
}

/// Résultat d'un chat en streaming.
pub struct StreamReply {
    pub model: Model,
    pub attestation: AttestationReport,
    pub freshness: Option<Freshness>,
    pub instances_verified: usize,
    pub instances_total: usize,
    /// Texte complet déchiffré.
    pub text: String,
    /// Jetons consommés (`prompt_tokens`, `completion_tokens`, …), lus dans le flux déchiffré.
    pub usage: Option<serde_json::Value>,
    /// Solde restant, annoncé par la passerelle (absent en direct).
    pub balance: Option<BalanceNotice>,
}

/// Instance retenue pour un envoi : attestée à l'instant et munie d'un nonce d'invocation.
struct Selected {
    instance: E2eInstance,
    report: AttestationReport,
    freshness: Option<Freshness>,
    verified: usize,
    total: usize,
}

/// Choisit une instance dont l'attestation vient de passer. Échoue si aucune ne convient :
/// rien n'est alors envoyé.
fn choose_instance(att: Attestation) -> Result<Selected, Error> {
    // Toutes les instances proposées, y compris celles dont la vérification a été abandonnée
    // parce qu'une autre était déjà prête (voir `attest_first`).
    let total = att.instances.instances.len();
    let mut verified = Vec::new();
    let mut refusals = Vec::new();
    for (id, outcome) in att.results {
        match outcome {
            Ok(report) => verified.push(report),
            Err(e) => refusals.push(format!("{id} : {e}")),
        }
    }
    let count = verified.len();
    verified
        .into_iter()
        .find_map(|report| {
            att.instances
                .instances
                .iter()
                .find(|i| i.instance_id == report.instance_id && !i.nonces.is_empty())
                .map(|i| (i.clone(), report))
        })
        .map(|(instance, report)| Selected {
            instance,
            report,
            freshness: att.freshness,
            verified: count,
            total,
        })
        .ok_or_else(|| {
            Error::Attestation(format!(
                "aucune instance attestée disponible ({total} proposée(s)). {}",
                refusals.join(" ; ")
            ))
        })
}

/// Lit les événements SSE chiffrés de `/e2e/invoke`, ligne par ligne.
struct StreamParser {
    response_key: e2ee::ResponseKey,
    stream_key: Option<e2ee::StreamKey>,
    text: String,
    usage: Option<serde_json::Value>,
    balance: Option<BalanceNotice>,
    done: bool,
    /// Fin de réponse vue (raison de fin, usage final ou `[DONE]`) : sinon, la réponse a été
    /// coupée en route.
    finished: bool,
}

impl StreamParser {
    fn new(response_key: e2ee::ResponseKey) -> Self {
        Self {
            response_key,
            stream_key: None,
            text: String::new(),
            usage: None,
            balance: None,
            done: false,
            finished: false,
        }
    }

    /// Traite une ligne. Renvoie vrai à la fin du flux (`[DONE]`).
    fn feed(&mut self, line: &str, on_text: &mut impl FnMut(&str)) -> Result<bool, Error> {
        let Some(raw) = line.strip_prefix("data: ").map(str::trim) else {
            return Ok(false);
        };
        if raw == "[DONE]" {
            self.done = true;
            self.finished = true;
            return Ok(true);
        }
        let Ok(event) = serde_json::from_str::<serde_json::Value>(raw) else {
            return Ok(false);
        };
        if let Some(b) = event.get("mycel_balance") {
            // Annonce en clair de la passerelle, après la réponse.
            self.balance = Some(BalanceNotice {
                balance_usd: b["balance_usd"].as_f64().unwrap_or(0.0),
                low: b["low"].as_bool().unwrap_or(false),
            });
            return Ok(false);
        }
        if self.done {
            // Rien d'autre n'est accepté après la fin de la réponse chiffrée.
            return Ok(false);
        }
        if let Some(ct) = event["e2e_init"].as_str() {
            self.stream_key = Some(self.response_key.stream_key(ct)?);
        } else if let Some(chunk) = event["e2e"].as_str() {
            let key = self
                .stream_key
                .as_ref()
                .ok_or_else(|| Error::Crypto("morceau reçu avant e2e_init".into()))?;
            let plain = key.decrypt_chunk(chunk)?;
            for inner in plain.lines() {
                let Some(inner) = inner.strip_prefix("data: ").map(str::trim) else {
                    continue;
                };
                if inner == "[DONE]" {
                    self.finished = true;
                    continue;
                }
                let Ok(v) = serde_json::from_str::<serde_json::Value>(inner) else {
                    continue;
                };
                if let Some(t) = v["choices"][0]["delta"]["content"].as_str() {
                    self.text.push_str(t);
                    on_text(t);
                }
                if v["choices"][0]["finish_reason"].is_string() {
                    self.finished = true;
                }
                if v["usage"].is_object() {
                    self.usage = Some(v["usage"].clone());
                    self.finished = true;
                }
            }
        } else if event["usage"].is_object() {
            // Événement en clair prévu par la référence Chutes, pas encore observé en pratique.
            self.usage = Some(event["usage"].clone());
            self.finished = true;
        } else if let Some(e) = event["mycel_error"].as_str() {
            // Message de la passerelle, en clair (solde épuisé, par exemple).
            // Texte de la passerelle tel quel (en anglais) : l'app l'affiche directement.
            return Err(Error::Other(e.to_string()));
        } else if !event["e2e_error"].is_null() {
            return Err(Error::Other(format!(
                "erreur de l'instance : {}",
                event["e2e_error"]
            )));
        }
        Ok(false)
    }
}
