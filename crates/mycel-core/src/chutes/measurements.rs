//! Empreintes de référence des images Chutes : quel logiciel tourne dans l'enclave.
//!
//! Le quote TDX prouve que l'instance est un vrai TD Intel, hors mode debug. Il ne dit pas, à
//! lui seul, quel logiciel y tourne : un mineur pourrait lancer sa propre image, qui lirait les
//! messages. Les registres de mesure (MRTD, RTMR0 à RTMR3) sont l'empreinte de ce qui a démarré
//! dans le TD. On exige qu'ils correspondent exactement à une configuration publiée par Chutes
//! (`GET /servers/tdx/measurements`).
//!
//! La liste vient **directement de Chutes** (HTTPS), jamais de la passerelle : une passerelle
//! malveillante ne peut donc pas y ajouter une image. Si Chutes est injoignable, on utilise la
//! copie intégrée au code ([`EMBEDDED`]), lisible et vérifiable dans le dépôt.

use serde::Deserialize;

use crate::chutes::Error;

/// Liste publique de Chutes.
pub const CHUTES_MEASUREMENTS_URL: &str = "https://api.chutes.ai/servers/tdx/measurements";
/// Copie du 27 novembre 2026 (42 configurations, images 1.4.0 à 1.5.0).
const EMBEDDED: &str = include_str!("tdx_measurements.json");

/// Une configuration de référence (une image Chutes sur un type de machine).
#[derive(Debug, Clone, Deserialize)]
pub struct Reference {
    #[serde(default)]
    pub version: String,
    pub name: String,
    pub mrtd: String,
    pub rtmr0: String,
    pub rtmr1: String,
    pub rtmr2: String,
    pub rtmr3: String,
}

/// D'où vient la liste utilisée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Récupérée chez Chutes, complétée par la copie intégrée.
    Chutes,
    /// Copie intégrée seule (Chutes injoignable).
    Embedded,
}

/// Ensemble des configurations acceptées.
#[derive(Debug, Clone)]
pub struct References {
    pub list: Vec<Reference>,
    pub source: Source,
}

impl References {
    /// Copie intégrée au code.
    pub fn embedded() -> Self {
        Self {
            list: serde_json::from_str(EMBEDDED).expect("tdx_measurements.json valide"),
            source: Source::Embedded,
        }
    }

    /// Liste de Chutes, complétée par la copie intégrée ; la copie seule si Chutes est
    /// injoignable ou répond mal.
    pub async fn load(http: &reqwest::Client) -> Self {
        let mut refs = Self::embedded();
        let fetched: Option<Vec<Reference>> = async {
            let resp = http.get(CHUTES_MEASUREMENTS_URL).send().await.ok()?;
            resp.error_for_status().ok()?.json().await.ok()
        }
        .await;
        if let Some(list) = fetched.filter(|l| !l.is_empty()) {
            refs.list.extend(list);
            refs.source = Source::Chutes;
        }
        refs
    }

    /// Configuration dont les cinq registres correspondent exactement, s'il y en a une.
    pub fn find(&self, mr_td: &str, rtmrs: &[String; 4]) -> Option<&Reference> {
        let eq = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
        self.list.iter().find(|r| {
            eq(&r.mrtd, mr_td)
                && eq(&r.rtmr0, &rtmrs[0])
                && eq(&r.rtmr1, &rtmrs[1])
                && eq(&r.rtmr2, &rtmrs[2])
                && eq(&r.rtmr3, &rtmrs[3])
        })
    }

    /// Exige une configuration publiée. Renvoie son nom, pour l'affichage.
    pub fn require(&self, mr_td: &str, rtmrs: &[String; 4]) -> Result<String, Error> {
        self.find(mr_td, rtmrs)
            .map(|r| format!("{} (image {})", r.name, r.version))
            .ok_or_else(|| {
                Error::Attestation(format!(
                    "logiciel non reconnu : MRTD/RTMR ne correspondent à aucune des {} \
                     configurations publiées par Chutes (MRTD {})",
                    self.list.len(),
                    mr_td
                ))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Registres réels d'une instance Qwen3.6 (8× PRO 6000), relevés le 27 novembre 2026.
    fn real() -> (String, [String; 4]) {
        (
            "261ce538b435e2d0e85fc97e254bc99154c507b7a8e13d59b69f8532384f1d0bfaadfddf3fccc6e0a411203840bbee8d".into(),
            [
                "bacb4abf7b19aba4a8307ebc7244706745de4fa627e669e7f06fd35c3303eea1903f58dc143d27b557da1a986e0e95f6".into(),
                "d3a862ff47357f374fc72c7f02a480a13790d1805e24aaa8de1f03994256625ce0f593ae35ea8f0c24d09f7df36cb0ed".into(),
                "da23f73e0fddeb8128f706ecfbecbcf8cee34af7e4907d8fbc85e9b216acee27bf6cc3655eaf4d33cab76adea79fa153".into(),
                "d9dc4c6079fb12a21ad2aa8e329d8bfa61aaa13d3ffd10a93a2c4e82f0e35efbf28f5cf3bed0c0c1b517a7c327a25226".into(),
            ],
        )
    }

    #[test]
    fn embedded_list_accepts_real_instance() {
        let refs = References::embedded();
        assert!(refs.list.len() >= 42);
        let (mrtd, rtmrs) = real();
        let name = refs.require(&mrtd, &rtmrs).unwrap();
        assert!(name.contains("pro_6000"), "{name}");
    }

    #[test]
    fn any_changed_register_is_rejected() {
        let refs = References::embedded();
        let (mrtd, rtmrs) = real();
        // Image modifiée : un seul registre différent suffit à refuser.
        for i in 0..4 {
            let mut bad = rtmrs.clone();
            bad[i].replace_range(0..2, "00");
            assert!(refs.require(&mrtd, &bad).is_err(), "RTMR{i}");
        }
        let mut bad_mrtd = mrtd.clone();
        bad_mrtd.replace_range(0..2, "00");
        assert!(refs.require(&bad_mrtd, &rtmrs).is_err());
    }
}
