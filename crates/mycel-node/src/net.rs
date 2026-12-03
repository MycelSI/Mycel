//! Réseau : adresse IP publique, ouverture du port sur la box (UPnP), détection du CGNAT.
//!
//! L'ouverture est demandée pour une heure ([`LEASE`]) et renouvelée tant que le nœud tourne :
//! si le nœud s'arrête sans pouvoir la refermer (panne, PC coupé), la box la retire d'elle-même.
//! À l'arrêt normal, elle est refermée tout de suite.

use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::time::Duration;

use igd_next::PortMappingProtocol;
use igd_next::aio::Gateway;
use igd_next::aio::tokio::Tokio;

use crate::config::API;

/// Durée de l'ouverture demandée à la box (secondes).
pub const LEASE: u32 = 3600;
/// Renouvellement bien avant la fin.
pub const RENEW_EVERY: Duration = Duration::from_secs(20 * 60);
const DESCRIPTION: &str = "Mycel node";

/// IP publique vue depuis Internet (Mycel la renvoie sans la noter).
pub async fn public_ip() -> Option<IpAddr> {
    let text = reqwest::Client::new()
        .get(format!("{API}/mycel/nodes/whoami"))
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .text()
        .await
        .ok()?;
    text.trim().parse().ok()
}

/// Adresse partagée par l'opérateur (CGNAT, 100.64.0.0/10) ou privée : la box elle-même n'est
/// pas joignable depuis Internet.
pub fn is_shared(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_private() || (o[0] == 100 && (64..128).contains(&o[1]))
        }
        IpAddr::V6(_) => false,
    }
}

pub fn sslip(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => format!("{}.sslip.io", v4.to_string().replace('.', "-")),
        IpAddr::V6(v6) => format!("{}.sslip.io", v6.to_string().replace(':', "-")),
    }
}

pub struct PortMap {
    gateway: Gateway<Tokio>,
    local: SocketAddr,
    pub external_port: u16,
    pub external_ip: Option<IpAddr>,
    permanent: bool,
}

/// Cherche la box et y ouvre `external_port` vers `local_port` de cette machine.
pub async fn open_port(external_port: u16, local_port: u16) -> Result<PortMap, String> {
    let mut opts = igd_next::SearchOptions::default();
    opts.timeout = Some(Duration::from_secs(5));
    let gateway = igd_next::aio::tokio::search_gateway(opts)
        .await
        .map_err(|_| "aucune box compatible UPnP trouvée (UPnP désactivé ?)".to_string())?;
    // Adresse locale de cette machine du côté de la box.
    let local_ip = UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| {
            s.connect(gateway.addr)?;
            s.local_addr()
        })
        .map(|a| a.ip())
        .map_err(|e| format!("adresse locale introuvable : {e}"))?;
    let local = SocketAddr::new(local_ip, local_port);
    let external_ip = gateway.get_external_ip().await.ok();
    let mut map = PortMap {
        gateway,
        local,
        external_port,
        external_ip,
        permanent: false,
    };
    match map.add(LEASE).await {
        Ok(()) => {}
        // Certaines box n'acceptent que des ouvertures sans durée : on la refermera à l'arrêt.
        Err(_) if map.add(0).await.is_ok() => map.permanent = true,
        Err(e) => return Err(e),
    }
    Ok(map)
}

impl PortMap {
    async fn add(&self, lease: u32) -> Result<(), String> {
        self.gateway
            .add_port(
                PortMappingProtocol::TCP,
                self.external_port,
                self.local,
                lease,
                DESCRIPTION,
            )
            .await
            .map_err(|e| match e {
                igd_next::AddPortError::PortInUse => format!(
                    "le port {} de la box est déjà utilisé par un autre appareil",
                    self.external_port
                ),
                other => format!("la box refuse d'ouvrir le port : {other}"),
            })
    }

    pub async fn renew(&self) -> Result<(), String> {
        self.add(if self.permanent { 0 } else { LEASE }).await
    }

    pub async fn close(&self) {
        let _ = self
            .gateway
            .remove_port(PortMappingProtocol::TCP, self.external_port)
            .await;
    }

    pub fn describe(&self) -> String {
        format!(
            "port {} ouvert automatiquement sur la box (UPnP{})",
            self.external_port,
            if self.permanent {
                ""
            } else {
                ", renouvelé toutes les 20 min"
            }
        )
    }
}
