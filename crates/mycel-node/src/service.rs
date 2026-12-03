//! Démarrage avec le système, et arrêt seulement à la demande de l'opérateur.
//!
//! - Linux : service systemd (système avec sudo, sinon service de l'utilisateur) ;
//! - macOS : LaunchAgent (au démarrage de la session) ;
//! - Windows : tâche planifiée à l'ouverture de session, sans fenêtre.
//!
//! Le gestionnaire relance le nœud s'il plante. `stop` le désactive : il ne repart plus, même
//! après un redémarrage, tant que l'opérateur ne lance pas `start`.

use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use crate::config::{Config, dir};

#[cfg(target_os = "linux")]
const NAME: &str = "mycel-node";
#[cfg(target_os = "macos")]
const LABEL: &str = "xyz.mycels.node";
#[cfg(windows)]
const TASK: &str = "MycelNode";

fn run(cmd: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(cmd)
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
        let _ = stop_service();
        std::fs::copy(&current, &target).map_err(|e| format!("copie du programme : {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755));
        }
    }
    Ok(target)
}

/// Installe le service et le démarre.
pub fn install() -> Result<(), String> {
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
            run("systemctl", &["enable", "--now", NAME])?;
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
            run("systemctl", &["--user", "enable", "--now", NAME])?;
            // Pour démarrer avec la machine, même sans session ouverte.
            let user = std::env::var("USER").unwrap_or_default();
            if run("loginctl", &["enable-linger", &user]).is_err() {
                eprintln!(
                    "Note : le nœud démarrera à l'ouverture de votre session. Pour qu'il démarre avec la machine : sudo loginctl enable-linger {user}"
                );
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var("HOME").unwrap_or_default();
        let plist = PathBuf::from(&home).join(format!("Library/LaunchAgents/{LABEL}.plist"));
        let _ = std::fs::create_dir_all(plist.parent().unwrap_or(&plist));
        let body = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>{LABEL}</string>
<key>ProgramArguments</key><array><string>{bin_s}</string><string>run</string></array>
<key>RunAtLoad</key><true/>
<key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
</dict></plist>
"#
        );
        std::fs::write(&plist, body).map_err(|e| e.to_string())?;
        let p = plist.to_string_lossy().to_string();
        let _ = run("launchctl", &["unload", &p]);
        run("launchctl", &["load", "-w", &p])?;
    }
    #[cfg(windows)]
    {
        // conhost --headless : pas de fenêtre de console pour le nœud.
        let action = format!("conhost.exe --headless \"{bin_s}\" run");
        run(
            "schtasks",
            &[
                "/Create", "/F", "/SC", "ONLOGON", "/RL", "LIMITED", "/TN", TASK, "/TR", &action,
            ],
        )?;
        run("schtasks", &["/Run", "/TN", TASK])?;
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
    let _ = bin_s;
    Ok(())
}

/// Arrête le service et le désactive (il ne repart plus au démarrage).
fn stop_service() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        if is_root() {
            run("systemctl", &["disable", "--now", NAME]).map(|_| ())
        } else {
            run("systemctl", &["--user", "disable", "--now", NAME]).map(|_| ())
        }
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var("HOME").unwrap_or_default();
        let plist = PathBuf::from(&home).join(format!("Library/LaunchAgents/{LABEL}.plist"));
        run("launchctl", &["unload", "-w", &plist.to_string_lossy()]).map(|_| ())
    }
    #[cfg(windows)]
    {
        let _ = run("schtasks", &["/End", "/TN", TASK]);
        run("schtasks", &["/Change", "/TN", TASK, "/DISABLE"]).map(|_| ())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        Err("système non pris en charge".into())
    }
}

/// Demande au nœud de s'arrêter proprement (il referme le port de la box), puis arrête le service.
pub fn stop(cfg: &mut Config) -> Result<(), String> {
    cfg.enabled = false;
    cfg.save().map_err(|e| e.to_string())?;
    let _ = std::fs::write(dir().join("stop"), b"");
    // Le nœud regarde toutes les 2 s : on lui laisse le temps de refermer le port.
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(500));
        if !dir().join("stop").exists() {
            break;
        }
    }
    let _ = std::fs::remove_file(dir().join("stop"));
    stop_service()
}

pub fn start(cfg: &mut Config) -> Result<(), String> {
    cfg.enabled = true;
    cfg.save().map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(dir().join("stop"));
    install()
}

pub fn uninstall(cfg: &mut Config) -> Result<(), String> {
    let _ = stop(cfg);
    #[cfg(target_os = "linux")]
    {
        if is_root() {
            let _ = std::fs::remove_file("/etc/systemd/system/mycel-node.service");
            let _ = run("systemctl", &["daemon-reload"]);
        } else {
            let home = std::env::var("HOME").unwrap_or_default();
            let _ = std::fs::remove_file(
                PathBuf::from(home).join(".config/systemd/user/mycel-node.service"),
            );
            let _ = run("systemctl", &["--user", "daemon-reload"]);
        }
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var("HOME").unwrap_or_default();
        let _ = std::fs::remove_file(
            PathBuf::from(home).join(format!("Library/LaunchAgents/{LABEL}.plist")),
        );
    }
    #[cfg(windows)]
    {
        let _ = run("schtasks", &["/Delete", "/F", "/TN", TASK]);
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
    let _ = std::fs::remove_dir_all(dir());
    Ok(())
}
