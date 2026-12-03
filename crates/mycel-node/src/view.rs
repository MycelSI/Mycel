//! Affichage de l'état du nœud dans le terminal. Fermer l'affichage n'arrête pas le nœud.

use std::io::Write;
use std::time::{Duration, Instant};

use crossterm::{cursor, execute, terminal};

use crate::Status;
use crate::config::{APP, Config, dir};

pub fn read_status() -> Option<Status> {
    let text = std::fs::read_to_string(dir().join("status.json")).ok()?;
    serde_json::from_str(&text).ok()
}

/// Ce que Mycel voit de ce nœud (sondes toutes les 10 min).
#[derive(Default)]
struct Seen {
    registered: bool,
    online: bool,
    uptime_24h: Option<f64>,
    uptime_7d: Option<f64>,
    share_7d: Option<f64>,
    checked: bool,
    /// Mycel n'a pas répondu à la dernière demande.
    unreachable: bool,
}

async fn seen_by_mycel(wallet: &str, node: &str) -> Option<Seen> {
    let v: serde_json::Value = reqwest::Client::new()
        .get(format!(
            "{}/mycel/nodes/stats?wallet={wallet}",
            crate::config::api()
        ))
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .ok()?
        .json()
        .await
        .ok()?;
    let mine = v["nodes"]
        .as_array()?
        .iter()
        .find(|n| n["node"].as_str() == Some(node))
        .cloned();
    Some(match mine {
        Some(n) => Seen {
            registered: true,
            online: n["online"].as_bool().unwrap_or(false),
            uptime_24h: n["uptime_24h"].as_f64(),
            uptime_7d: n["uptime_7d"].as_f64(),
            share_7d: n["share_7d"].as_f64(),
            checked: true,
            unreachable: false,
        },
        None => Seen {
            checked: true,
            ..Default::default()
        },
    })
}

fn pct(v: Option<f64>) -> String {
    v.map(|x| format!("{:.1} %", x * 100.0))
        .unwrap_or_else(|| "—".into())
}

fn bytes(n: u64) -> String {
    let n = n as f64;
    if n >= 1e9 {
        format!("{:.2} Go", n / 1e9)
    } else if n >= 1e6 {
        format!("{:.1} Mo", n / 1e6)
    } else {
        format!("{:.0} Ko", n / 1e3)
    }
}

fn duration(secs: u64) -> String {
    let (d, h, m) = (secs / 86_400, secs % 86_400 / 3600, secs % 3600 / 60);
    if d > 0 {
        format!("{d} j {h} h")
    } else if h > 0 {
        format!("{h} h {m} min")
    } else {
        format!("{m} min")
    }
}

fn render(cfg: &Config, s: Option<&Status>, seen: &Seen) -> String {
    let now = crate::now();
    let mut o = String::new();
    let alive = s.is_some_and(|s| now.saturating_sub(s.updated_at) < 10);
    let state = match s {
        Some(s) if s.state.starts_with("error") => {
            format!("✗ {}", s.state.trim_start_matches("error: "))
        }
        Some(s) if s.state == "stopped" || !alive => {
            "○ Arrêté (mycel-node start pour le relancer)".into()
        }
        Some(s) if s.state == "starting" => "… Démarrage".into(),
        Some(_) => "● En marche".into(),
        None => "○ Pas encore démarré".into(),
    };
    o += &format!("  MYCEL NODE   {state}\n");
    o += "  ──────────────────────────────────────────────────────────────\n";
    o += &format!("  Portefeuille   {}\n", cfg.wallet);
    o += &format!("  Nœud           {}\n", cfg.node);
    if let Some(s) = s {
        o += &format!(
            "  Adresse        {}\n",
            if s.url.is_empty() { "—" } else { &s.url }
        );
        o += &format!(
            "  Box / port     {}{}\n",
            if s.port_ok { "" } else { "⚠ " },
            if s.port.is_empty() { "—" } else { &s.port }
        );
        o += &format!("  Certificat     {}\n", s.cert);
        o += &format!(
            "  Réseau Tor     {}\n",
            if s.guards > 0 {
                format!("{} relais de garde connus", s.guards)
            } else {
                "chargement de la carte…".into()
            }
        );
        if alive {
            o += &format!(
                "  Trafic         {} en cours · {} au total · {} relayés · depuis {}\n",
                s.active,
                s.total,
                bytes(s.bytes),
                duration(now.saturating_sub(s.started_at))
            );
        }
    }
    o += "\n";
    if !seen.checked && seen.unreachable {
        o += "  Vu par Mycel   Mycel ne répond pas pour l'instant (nouvel essai dans une minute)\n";
    } else if !seen.checked {
        o += "  Vu par Mycel   …\n";
    } else if !seen.registered {
        o += "  Vu par Mycel   pas encore enregistré. Ouvrez ce lien et signez avec votre portefeuille :\n";
        let url = s.map(|s| s.url.as_str()).unwrap_or("");
        o += &format!("                 {}\n", cfg.link(url));
    } else {
        o += &format!(
            "  Vu par Mycel   {} · disponibilité 24 h {} · 7 j {} · part du réseau {}\n",
            if seen.online {
                "en ligne"
            } else {
                "hors ligne"
            },
            pct(seen.uptime_24h),
            pct(seen.uptime_7d),
            pct(seen.share_7d),
        );
    }
    o += "  Récompenses    pas encore distribuées — la disponibilité est comptée depuis l'enregistrement\n";
    o += &format!("  Tableau de bord {APP}/mining\n");
    o += "\n  Commandes : mycel-node stop · start · uninstall · link\n";
    o += "  Ctrl+C ferme cet affichage — le nœud continue de tourner.\n";
    o
}

pub async fn show() -> i32 {
    let Some(cfg) = Config::load() else {
        eprintln!("Nœud pas encore installé : mycel-node setup 0xVOTRE_PORTEFEUILLE");
        return 2;
    };
    let mut seen = Seen::default();
    let mut last_check: Option<Instant> = None;
    let mut out = std::io::stdout();
    let _ = execute!(out, cursor::Hide);
    loop {
        if last_check.is_none_or(|t| t.elapsed() > Duration::from_secs(60)) {
            match seen_by_mycel(&cfg.wallet, &cfg.node).await {
                Some(s) => seen = s,
                None => seen.unreachable = true,
            }
            last_check = Some(Instant::now());
        }
        let screen = render(&cfg, read_status().as_ref(), &seen);
        let _ = execute!(
            out,
            cursor::MoveTo(0, 0),
            terminal::Clear(terminal::ClearType::All)
        );
        let _ = out.write_all(screen.as_bytes());
        let _ = out.flush();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
    }
    let _ = execute!(out, cursor::Show);
    println!();
    0
}
