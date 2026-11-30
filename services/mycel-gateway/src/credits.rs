//! Crédits anonymes, côté passerelle : les clés de signature (une par valeur).
//!
//! Les clés sont créées au premier démarrage dans `credit-keys.txt`, à côté de la base des
//! soldes, lisible par le seul propriétaire. **Elles valent de l'argent** : qui les détient peut
//! fabriquer des crédits. Et si elles sont perdues, les jetons en circulation ne valent plus
//! rien. Ce fichier doit donc être sauvegardé avec la base, jamais publié.
//!
//! Voir `mycel-credits` pour le protocole.

use std::path::Path;

use mycel_credits::{DENOMS_CENTS, KeyInfo, PublicKeys, SecretKeys};

pub struct Keys {
    pub secret: SecretKeys,
    pub public: PublicKeys,
    pub infos: Vec<KeyInfo>,
    pub fingerprint: String,
}

impl Keys {
    fn from_secret(secret: SecretKeys) -> Result<Self, String> {
        let public = secret.public().map_err(|e| e.to_string())?;
        let infos = public.infos().map_err(|e| e.to_string())?;
        let fingerprint = public.fingerprint().map_err(|e| e.to_string())?;
        Ok(Self {
            secret,
            public,
            infos,
            fingerprint,
        })
    }

    /// Relit les clés, ou les crée si le fichier n'existe pas encore.
    pub fn load_or_create(dir: &Path) -> Result<Self, String> {
        let path = dir.join("credit-keys.txt");
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                let secret = SecretKeys::from_text(&text).map_err(|e| format!("{e}"))?;
                // Une valeur manquante (fichier tronqué) serait un jeu de clés différent.
                if DENOMS_CENTS.iter().any(|&d| !secret.has(d)) {
                    return Err("credit-keys.txt incomplet".into());
                }
                Self::from_secret(secret)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let secret = SecretKeys::generate(&DENOMS_CENTS).map_err(|e| format!("{e}"))?;
                let text = secret.to_text().map_err(|e| format!("{e}"))?;
                write_private(&path, &text).map_err(|e| format!("credit-keys.txt : {e}"))?;
                Self::from_secret(secret)
            }
            Err(e) => Err(format!("credit-keys.txt : {e}")),
        }
    }
}

/// Écrit un fichier lisible par le seul propriétaire, sans jamais écraser un fichier existant.
fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()
}
