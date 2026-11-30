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

    /// Relit les clés, ou les crée si le fichier n'existe pas encore. `in_use` : des crédits
    /// ont déjà été émis avec ce registre. Créer de nouvelles clés rendrait alors sans valeur
    /// tous les jetons en circulation : on refuse de démarrer, il faut restaurer la sauvegarde.
    pub fn load_or_create(dir: &Path, in_use: bool) -> Result<Self, String> {
        let path = dir.join("credit-keys.txt");
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                let secret = SecretKeys::from_text(&text).map_err(|e| {
                    format!("credit-keys.txt illisible ({e}) : restaurer la sauvegarde")
                })?;
                // Une valeur manquante (fichier tronqué) serait un jeu de clés différent.
                if DENOMS_CENTS.iter().any(|&d| !secret.has(d)) {
                    return Err("credit-keys.txt incomplet".into());
                }
                Self::from_secret(secret)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if in_use {
                    return Err(
                        "credit-keys.txt absent alors que des crédits ont été émis : \
                                restaurer la sauvegarde (de nouvelles clés annuleraient les \
                                jetons en circulation)"
                            .into(),
                    );
                }
                let secret = SecretKeys::generate(&DENOMS_CENTS).map_err(|e| format!("{e}"))?;
                let text = secret.to_text().map_err(|e| format!("{e}"))?;
                write_private(&path, &text).map_err(|e| format!("credit-keys.txt : {e}"))?;
                Self::from_secret(secret)
            }
            Err(e) => Err(format!("credit-keys.txt : {e}")),
        }
    }
}

/// Écrit un fichier lisible par le seul propriétaire. Écrit d'abord à côté puis renomme : une
/// coupure ne laisse jamais un fichier à moitié écrit sous le vrai nom.
fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("txt.tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(&tmp)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_created_once_and_never_silently_replaced() {
        let dir = std::env::temp_dir().join(format!("mycel-keys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Registre déjà utilisé et pas de fichier : refus, rien n'est créé.
        assert!(Keys::load_or_create(&dir, true).is_err());
        assert!(!dir.join("credit-keys.txt").exists());
        // Premier démarrage : créées ; ensuite relues à l'identique.
        let a = Keys::load_or_create(&dir, false).unwrap();
        let b = Keys::load_or_create(&dir, true).unwrap();
        assert_eq!(a.fingerprint, b.fingerprint);
        // Fichier abîmé : refus (pas de nouvelles clés).
        std::fs::write(dir.join("credit-keys.txt"), "").unwrap();
        assert!(Keys::load_or_create(&dir, false).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
