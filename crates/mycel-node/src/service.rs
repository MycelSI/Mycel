//! Démarrage avec le système, et arrêt seulement à la demande de l'opérateur.
//!
//! - Linux : service systemd (système avec sudo, sinon service de l'utilisateur) ;
//! - macOS : LaunchAgent (à l'ouverture de la session) ;
//! - Windows : clé « Exécuter » de l'utilisateur (HKCU\\…\\Run), sans droits d'administrateur
//!   (une tâche planifiée « à l'ouverture de session » en demande) ; un petit superviseur
//!   (`mycel-node supervise`) relance le nœud s'il plante.
//!
//! Trois réglages séparés :
//! - **démarrer / arrêter** maintenant. Arrêté, le nœud referme le port de la box et ne repart
//!   pas, même après un redémarrage, tant que l'opérateur ne le relance pas (`enabled`) ;
//! - **démarrage automatique** avec le système (`autostart`) ;
//! - **désinstaller**.
//!
//! Le gestionnaire du système relance le nœud s'il plante.

use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use crate::config::{Config, dir};

#[cfg(target_os = "linux")]
const NAME: &str = "mycel-node";
#[cfg(target_os = "macos")]
const LABEL: &str = "xyz.mycels.node";
#[cfg(windows)]
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const RUN_VALUE: &str = "MycelNode";

/// Windows : aucun processus lancé d'ici n'ouvre de fenêtre de console.
fn command(cmd: &str) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(cmd);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}

fn run(cmd: &str, args: &[&str]) -> Result<String, String> {
    let out = command(cmd)
        .args(args)
        .output()
        .map_err(|e| format!("{cmd} : {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!(
            "{cmd} {} : {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// Ouvre une adresse dans le navigateur par défaut.
pub fn open_browser(url: &str) {
    #[cfg(windows)]
    let _ = command("rundll32")
        .args(["url.dll,FileProtocolHandler", url])
        .spawn();
    #[cfg(target_os = "macos")]
    let _ = command("open").arg(url).spawn();
    #[cfg(target_os = "linux")]
    let _ = command("xdg-open").arg(url).spawn();
}

/// Linux lancé en root (sudo) : service système, réglages dans /var/lib/mycel-node.
pub fn is_root() -> bool {
    cfg!(unix) && run("id", &["-u"]).map(|s| s.trim() == "0").unwrap_or(false)
}

/// Où le binaire est copié pour que le service le retrouve.
fn installed_binary() -> PathBuf {
    if cfg!(windows) {
        dir().join("mycel-node.exe")
    } else if cfg!(target_os = "linux") && is_root() {
        "/usr/local/bin/mycel-node".into()
    } else if cfg!(target_os = "linux") {
        std::env::var("HOME")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join(".local/bin/mycel-node")
    } else {
        dir().join("mycel-node")
    }
}

/// Copie le binaire en cours à sa place définitive (sauf s'il y est déjà).
fn place_binary() -> Result<PathBuf, String> {
    let target = installed_binary();
    let current = std::env::current_exe().map_err(|e| e.to_string())?;
    if current.canonicalize().ok() != target.canonicalize().ok() {
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        // Un binaire en cours d'exécution ne peut pas être remplacé sous Windows : on l'arrête.
        stop_now();
        std::fs::copy(&current, &target).map_err(|e| format!("copie du programme : {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755));
        }
    }
    Ok(target)
}

#[cfg(target_os = "macos")]
fn plist_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_default();
    PathBuf::from(home).join(format!("Library/LaunchAgents/{LABEL}.plist"))
}

/// Enregistre le service auprès du système (démarrage automatique selon `cfg.autostart`),
/// puis démarre le nœud.
pub fn install(cfg: &Config) -> Result<(), String> {
    let bin = place_binary()?;
    let bin_s = bin.to_string_lossy().to_string();
    #[cfg(target_os = "linux")]
    {
        if is_root() {
            let unit = format!(
                "[Unit]\nDescription=Mycel node\nAfter=network-online.target\nWants=network-online.target\n\n\
                 [Service]\nExecStart={bin_s} run\nRestart=on-failure\nRestartSec=10\n\
                 DynamicUser=yes\nStateDirectory=mycel-node\nStateDirectoryMode=0755\n\
                 Environment=MYCEL_NODE_DIR=/var/lib/mycel-node\n\
                 AmbientCapabilities=CAP_NET_BIND_SERVICE\nNoNewPrivileges=yes\n\n\
                 [Install]\nWantedBy=multi-user.target\n"
            );
            std::fs::write("/etc/systemd/system/mycel-node.service", unit)
                .map_err(|e| format!("service systemd : {e}"))?;
            run("systemctl", &["daemon-reload"])?;
        } else {
            let home = std::env::var("HOME").unwrap_or_default();
            let unit_dir = PathBuf::from(&home).join(".config/systemd/user");
            std::fs::create_dir_all(&unit_dir).map_err(|e| e.to_string())?;
            let unit = format!(
                "[Unit]\nDescription=Mycel node\n\n[Service]\nExecStart={bin_s} run\n\
                 Restart=on-failure\nRestartSec=10\n\n[Install]\nWantedBy=default.target\n"
            );
            std::fs::write(unit_dir.join("mycel-node.service"), unit).map_err(|e| e.to_string())?;
            run("systemctl", &["--user", "daemon-reload"])?;
            // Pour démarrer avec la machine, même sans session ouverte (peut demander sudo).
            let user = std::env::var("USER").unwrap_or_default();
            let _ = run("loginctl", &["enable-linger", &user]);
        }
    }
    #[cfg(target_os = "macos")]
    {
        let plist = plist_path();
        let _ = std::fs::create_dir_all(plist.parent().unwrap_or(&plist));
        write_plist(&bin_s, cfg.autostart)?;
        let p = plist.to_string_lossy().to_string();
        let _ = run("launchctl", &["unload", &p]);
        run("launchctl", &["load", &p])?;
    }
    #[cfg(windows)]
    {
        // Ancienne installation par tâche planifiée : retirée si elle existe.
        let _ = run("schtasks", &["/Delete", "/F", "/TN", "MycelNode"]);
        // Pare-feu Windows : la règle demande les droits d'administrateur ; sinon Windows le
        // demandera lui-même au premier démarrage (« Autoriser l'accès »).
        let rule = format!("program={bin_s}");
        let _ = run(
            "netsh",
            &[
                "advfirewall",
                "firewall",
                "add",
                "rule",
                "name=Mycel node",
                "dir=in",
                "action=allow",
                &rule,
                "enable=yes",
            ],
        );
    }
    set_autostart(cfg.autostart)?;
    start_now()
}

#[cfg(target_os = "macos")]
fn write_plist(bin: &str, at_login: bool) -> Result<(), String> {
    let run_at_load = if at_login { "<true/>" } else { "<false/>" };
    let body = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>{LABEL}</string>
<key>ProgramArguments</key><array><string>{bin}</string><string>run</string></array>
<key>RunAtLoad</key>{run_at_load}
<key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
</dict></plist>
"#
    );
    std::fs::write(plist_path(), body).map_err(|e| e.to_string())
}

/// Démarrage automatique avec le système : oui ou non (sans démarrer ni arrêter maintenant).
pub fn set_autostart(on: bool) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let verb = if on { "enable" } else { "disable" };
        if is_root() {
            run("systemctl", &[verb, NAME]).map(|_| ())
        } else {
            run("systemctl", &["--user", verb, NAME]).map(|_| ())
        }
    }
    #[cfg(target_os = "macos")]
    {
        write_plist(&installed_binary().to_string_lossy(), on)
    }
    #[cfg(windows)]
    {
        if on {
            let value = format!("\"{}\" supervise", installed_binary().to_string_lossy());
            run(
                "reg",
                &[
                    "add", RUN_KEY, "/v", RUN_VALUE, "/t", "REG_SZ", "/d", &value, "/f",
                ],
            )
            .map(|_| ())
        } else {
            // Absente : rien à retirer.
            let _ = run("reg", &["delete", RUN_KEY, "/v", RUN_VALUE, "/f"]);
            Ok(())
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = on;
        Err("système non pris en charge".into())
    }
}

/// Lance le nœud maintenant, en arrière-plan.
fn start_now() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        if is_root() {
            run("systemctl", &["start", NAME]).map(|_| ())
        } else {
            run("systemctl", &["--user", "start", NAME]).map(|_| ())
        }
    }
    #[cfg(target_os = "macos")]
    {
        run("launchctl", &["start", LABEL]).map(|_| ())
    }
    #[cfg(windows)]
    {
        // Le superviseur, détaché : il lance le nœud et le relance s'il plante.
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        Command::new(installed_binary())
            .arg("supervise")
            .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("démarrage : {e}"))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        Err("système non pris en charge".into())
    }
}

/// Demande au nœud en marche de s'arrêter proprement (il referme le port de la box), puis
/// l'arrête de force s'il ne l'a pas fait.
fn stop_now() {
    let Some(status) = crate::view::read_status() else {
        return;
    };
    if status.state == "stopped" {
        return;
    }
    let _ = std::fs::write(dir().join("stop"), b"");
    // Le nœud regarde toutes les 2 s : on lui laisse le temps de refermer le port.
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(500));
        if !dir().join("stop").exists() {
            break;
        }
    }
    let _ = std::fs::remove_file(dir().join("stop"));
    #[cfg(target_os = "linux")]
    {
        if is_root() {
            let _ = run("systemctl", &["stop", NAME]);
        } else {
            let _ = run("systemctl", &["--user", "stop", NAME]);
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = run("launchctl", &["stop", LABEL]);
    }
    #[cfg(windows)]
    {
        if status.pid != 0 && status.pid != std::process::id() {
            let pid = status.pid.to_string();
            let _ = run("taskkill", &["/F", "/PID", &pid]);
        }
    }
}

/// Arrête le nœud ; il ne repart plus, même après un redémarrage, tant qu'on ne le relance pas.
pub fn stop(cfg: &mut Config) -> Result<(), String> {
    cfg.enabled = false;
    cfg.save().map_err(|e| e.to_string())?;
    stop_now();
    Ok(())
}

pub fn start(cfg: &mut Config) -> Result<(), String> {
    cfg.enabled = true;
    cfg.save().map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(dir().join("stop"));
    install(cfg)
}

pub fn autostart(cfg: &mut Config, on: bool) -> Result<(), String> {
    set_autostart(on)?;
    cfg.autostart = on;
    cfg.save().map_err(|e| e.to_string())
}

pub fn uninstall(cfg: &mut Config) -> Result<(), String> {
    let _ = stop(cfg);
    #[cfg(target_os = "linux")]
    {
        if is_root() {
            let _ = run("systemctl", &["disable", NAME]);
            let _ = std::fs::remove_file("/etc/systemd/system/mycel-node.service");
            let _ = run("systemctl", &["daemon-reload"]);
        } else {
            let _ = run("systemctl", &["--user", "disable", NAME]);
            let home = std::env::var("HOME").unwrap_or_default();
            let _ = std::fs::remove_file(
                PathBuf::from(home).join(".config/systemd/user/mycel-node.service"),
            );
            let _ = run("systemctl", &["--user", "daemon-reload"]);
        }
    }
    #[cfg(target_os = "macos")]
    {
        let p = plist_path();
        let _ = run("launchctl", &["unload", &p.to_string_lossy()]);
        let _ = std::fs::remove_file(p);
    }
    #[cfg(windows)]
    {
        let _ = run("reg", &["delete", RUN_KEY, "/v", RUN_VALUE, "/f"]);
        let _ = run("schtasks", &["/Delete", "/F", "/TN", "MycelNode"]);
        let _ = run(
            "netsh",
            &[
                "advfirewall",
                "firewall",
                "delete",
                "rule",
                "name=Mycel node",
            ],
        );
    }
    // Réglages, certificat, état. Sous Windows, le programme en cours ne peut pas s'effacer
    // lui-même : il reste dans le dossier jusqu'au prochain nettoyage.
    for entry in std::fs::read_dir(dir()).into_iter().flatten().flatten() {
        let path = entry.path();
        let _ = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
    }
    Ok(())
}

/// Windows : lance le nœud et le relance s'il plante (pas de gestionnaire de services sans
/// droits d'administrateur). S'arrête quand le nœud s'arrête normalement ou a été arrêté par
/// l'opérateur.
pub fn supervise() -> i32 {
    let Ok(exe) = std::env::current_exe() else {
        return 1;
    };
    loop {
        if !Config::load().is_some_and(|c| c.enabled) {
            return 0;
        }
        let ok = command(&exe.to_string_lossy())
            .arg("run")
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            return 0;
        }
        std::thread::sleep(Duration::from_secs(10));
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// Guillemets autour d'un chemin avec espaces, tels qu'ils arrivent dans le registre.
    /// Écrit et efface une clé d'essai (pas la clé « Exécuter ») : lancé à la main.
    #[test]
    #[ignore]
    fn registry_value_keeps_its_quotes() {
        let key = r"HKCU\Software\MycelNodeTest";
        let value = r#""C:\Users\x y\AppData\Local\MycelNode\mycel-node.exe" supervise"#;
        run(
            "reg",
            &[
                "add", key, "/v", RUN_VALUE, "/t", "REG_SZ", "/d", value, "/f",
            ],
        )
        .unwrap();
        let out = run("reg", &["query", key, "/v", RUN_VALUE]).unwrap();
        let _ = run("reg", &["delete", key, "/f"]);
        assert!(out.contains(value), "{out}");
    }
}
