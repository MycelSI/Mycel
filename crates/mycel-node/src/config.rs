//! Réglages du nœud et dossier de travail.
//!
//! Dossier : `%LOCALAPPDATA%\MycelNode` (Windows), `~/Library/Application Support/MycelNode`
//! (macOS), `~/.config/mycel-node` (Linux), ou `$MYCEL_NODE_DIR`.
//! Fichiers : `config.json` (réglages), `status.json` (état écrit par le nœud, lu par
//! l'interface), `stop` (demande d'arrêt), `certs/` (certificat HTTPS).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const APP: &str = "https://app.mycels.xyz";
pub const API: &str = "https://api.mycels.xyz";

/// Adresse de l'API de Mycel (MYCEL_NODE_API : essais avec une passerelle locale).
pub fn api() -> String {
    std::env::var("MYCEL_NODE_API")
        .ok()
        .filter(|a| !a.is_empty())
        .unwrap_or_else(|| API.to_string())
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Config {
    /// Adresse du portefeuille de l'opérateur (minuscules).
    pub wallet: String,
    /// Identifiant du nœud (40 caractères hexadécimaux), tiré au premier lancement.
    pub node: String,
    /// Nom de domaine choisi ; sinon `<ip>.sslip.io`, recalculé au démarrage.
    #[serde(default)]
    pub domain: Option<String>,
    /// Derrière un proxy HTTPS (serveur Mycel) : écoute en clair ici, pas d'UPnP ni de certificat.
    #[serde(default)]
    pub behind_proxy: Option<Proxy>,
    /// Faux après « mycel-node stop » : le nœud ne repart pas tant qu'on ne le relance pas.
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Démarrage automatique avec le système.
    #[serde(default = "yes")]
    pub autostart: bool,
    /// Secret du nœud (mode WebRTC : il s'en sert pour demander du travail à Mycel ; seule son
    /// empreinte est enregistrée chez Mycel). Tiré au premier lancement.
    #[serde(default)]
    pub secret: String,
}

/// Secret aléatoire (64 caractères hexadécimaux).
pub fn new_secret() -> String {
    let mut b = [0u8; 32];
    let _ = getrandom::fill(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Empreinte du secret, telle que Mycel l'enregistre.
pub fn secret_hash(secret: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(secret.as_bytes())
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Proxy {
    pub listen: String,
    /// Adresse publique complète, par ex. wss://node.mycels.xyz/tor
    pub public_url: String,
}

fn yes() -> bool {
    true
}

pub fn dir() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(find_dir).clone()
}

fn find_dir() -> PathBuf {
    if let Ok(d) = std::env::var("MYCEL_NODE_DIR")
        && !d.is_empty()
    {
        return d.into();
    }
    // Linux, installé avec sudo : service système, réglages dans /var/lib/mycel-node.
    if cfg!(target_os = "linux") {
        let system = PathBuf::from("/var/lib/mycel-node");
        let user = std::env::var("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                std::env::var("HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|_| ".".into())
                    .join(".config")
            })
            .join("mycel-node");
        if crate::service::is_root()
            || (!user.join("config.json").exists() && system.join("config.json").exists())
        {
            return system;
        }
        return user;
    }
    let home = || {
        std::env::var("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| ".".into())
    };
    if cfg!(windows) {
        std::env::var("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|_| home())
            .join("MycelNode")
    } else if cfg!(target_os = "macos") {
        home().join("Library/Application Support/MycelNode")
    } else {
        std::env::var("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| home().join(".config"))
            .join("mycel-node")
    }
}

pub fn parse_wallet(w: &str) -> Result<String, String> {
    let w = w.trim().to_ascii_lowercase();
    if w.len() == 42 && w.starts_with("0x") && w[2..].bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(w)
    } else {
        Err("adresse de portefeuille attendue : 0x suivi de 40 caractères hexadécimaux".into())
    }
}

pub fn new_node_id() -> String {
    let mut b = [0u8; 20];
    let _ = getrandom::fill(&mut b);
    b.iter().map(|x| format!("{x:02X}")).collect()
}

impl Config {
    pub fn load() -> Option<Self> {
        // Mode conteneur (serveur Mycel) : tout vient de l'environnement.
        if let (Ok(wallet), Ok(public_url)) = (
            std::env::var("MYCEL_NODE_WALLET"),
            std::env::var("MYCEL_NODE_PUBLIC_URL"),
        ) {
            let id_file = dir().join("node-id");
            let node = std::fs::read_to_string(&id_file)
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| s.len() == 40)
                .unwrap_or_else(|| {
                    let id = new_node_id();
                    let _ = std::fs::create_dir_all(dir());
                    let _ = std::fs::write(&id_file, &id);
                    id
                });
            return Some(Self {
                wallet: parse_wallet(&wallet).ok()?,
                node,
                domain: None,
                behind_proxy: Some(Proxy {
                    listen: std::env::var("MYCEL_NODE_LISTEN")
                        .unwrap_or_else(|_| "0.0.0.0:8090".into()),
                    public_url,
                }),
                enabled: true,
                autostart: true,
                secret: {
                    let file = dir().join("node-secret");
                    std::fs::read_to_string(&file)
                        .ok()
                        .map(|s| s.trim().to_string())
                        .filter(|s| s.len() >= 32)
                        .unwrap_or_else(|| {
                            let s = new_secret();
                            let _ = std::fs::write(&file, &s);
                            s
                        })
                },
            });
        }
        let text = std::fs::read_to_string(dir().join("config.json")).ok()?;
        let mut cfg: Self = serde_json::from_str(&text).ok()?;
        // Réglages d'avant le mode WebRTC : un secret est tiré et gardé.
        if cfg.secret.len() < 32 {
            cfg.secret = new_secret();
            let _ = cfg.save();
        }
        Some(cfg)
    }

    pub fn save(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(dir())?;
        let tmp = dir().join("config.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).unwrap_or_default())?;
        std::fs::rename(tmp, dir().join("config.json"))
    }

    /// Lien d'enregistrement : l'onglet Mining de l'application, prérempli.
    pub fn link(&self, url: &str) -> String {
        format!(
            "{APP}/mining?node={}&url={url}&wallet={}",
            self.node, self.wallet
        )
    }
}
