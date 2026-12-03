//! Mode WebRTC : pour un nœud que personne ne peut joindre (box sans adresse publique, double
//! NAT, VPN). Le nœud sort vers Mycel et attend du travail ; quand un navigateur veut passer
//! par lui, Mycel lui transmet l'offre WebRTC du navigateur, le nœud répond, et les deux se
//! connectent directement (le trafic ne passe pas par Mycel).
//!
//! Sur le canal de données : un premier message `relay=ip:port` (relais de garde choisi par le
//! navigateur, vérifié dans la carte du réseau Tor comme en mode direct), puis les octets du
//! lien Tor, chiffrés de bout en bout entre le navigateur et le relais de garde.

use std::net::SocketAddrV4;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use bytes::BytesMut;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{Mutex, mpsc};
use webrtc::data_channel::{DataChannel, DataChannelEvent};
use webrtc::peer_connection::{
    PeerConnection, PeerConnectionBuilder, PeerConnectionEventHandler, RTCConfigurationBuilder,
    RTCIceGatheringState, RTCIceServer, RTCSessionDescription,
};

use crate::Status;
use crate::relay::Relay;

/// Événements de la connexion WebRTC utiles ici : collecte des adresses terminée, canal ouvert
/// par le navigateur.
struct Events {
    gathered: mpsc::Sender<()>,
    channel: mpsc::Sender<Arc<dyn DataChannel>>,
}

#[async_trait::async_trait]
impl PeerConnectionEventHandler for Events {
    async fn on_ice_gathering_state_change(&self, state: RTCIceGatheringState) {
        if state == RTCIceGatheringState::Complete {
            let _ = self.gathered.try_send(());
        }
    }

    async fn on_data_channel(&self, data_channel: Arc<dyn DataChannel>) {
        let _ = self.channel.try_send(data_channel);
    }
}

#[derive(serde::Deserialize)]
struct Work {
    id: Option<u64>,
    offer: Option<String>,
    stun: Option<String>,
}

/// Demande du travail à Mycel sans fin, et sert chaque offre reçue.
pub async fn run(relay: Arc<Relay>, node: String, secret: String, status: Arc<Mutex<Status>>) {
    let http = reqwest::Client::new();
    loop {
        let body = serde_json::json!({
            "node": node,
            "secret": secret,
            "connections": relay.stats.total.load(Ordering::Relaxed),
            "bytes": relay.stats.bytes.load(Ordering::Relaxed),
        });
        let work: Result<Work, String> = async {
            let r = http
                .post(format!("{}/mycel/nodes/rtc/poll", crate::config::api()))
                .timeout(Duration::from_secs(45))
                .json(&body)
                .send()
                .await
                .map_err(|e| format!("Mycel injoignable ({e})"))?;
            if !r.status().is_success() {
                return Err(format!("Mycel refuse ({})", r.status()));
            }
            r.json().await.map_err(|e| e.to_string())
        }
        .await;
        match work {
            Ok(w) => {
                {
                    let mut s = status.lock().await;
                    s.rtc_code = "connected".into();
                    s.rtc_detail.clear();
                }
                if let (Some(id), Some(offer)) = (w.id, w.offer) {
                    let (relay, node, secret, http) =
                        (relay.clone(), node.clone(), secret.clone(), http.clone());
                    tokio::spawn(async move {
                        let _ = session(relay, http, &node, &secret, id, &offer, w.stun).await;
                    });
                }
            }
            Err(e) => {
                {
                    let mut s = status.lock().await;
                    s.rtc_code = "error".into();
                    s.rtc_detail = e;
                }
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        }
    }
}

/// Une connexion d'un navigateur : réponse WebRTC, puis relais vers le relais de garde.
async fn session(
    relay: Arc<Relay>,
    http: reqwest::Client,
    node: &str,
    secret: &str,
    id: u64,
    offer: &str,
    stun: Option<String>,
) -> Result<(), String> {
    let Some(permit) = relay.try_slot() else {
        return Err("plein".into());
    };
    let offer: serde_json::Value = serde_json::from_str(offer).map_err(|e| e.to_string())?;
    let sdp = offer["sdp"].as_str().ok_or("offre sans SDP")?.to_string();

    let ice_servers = stun
        .map(|url| {
            vec![RTCIceServer {
                urls: vec![url],
                ..Default::default()
            }]
        })
        .unwrap_or_default();
    let (gathered_tx, mut gathered_rx) = mpsc::channel(1);
    let (dc_tx, mut dc_rx) = mpsc::channel(1);
    let pc = PeerConnectionBuilder::new()
        .with_configuration(
            RTCConfigurationBuilder::default()
                .with_ice_servers(ice_servers)
                .build(),
        )
        .with_handler(Arc::new(Events {
            gathered: gathered_tx,
            channel: dc_tx,
        }))
        .with_udp_addrs(vec!["0.0.0.0:0"])
        .build()
        .await
        .map_err(|e| e.to_string())?;
    let result = async {
        pc.set_remote_description(RTCSessionDescription::offer(sdp).map_err(|e| e.to_string())?)
            .await
            .map_err(|e| e.to_string())?;
        let answer = pc.create_answer(None).await.map_err(|e| e.to_string())?;
        pc.set_local_description(answer)
            .await
            .map_err(|e| e.to_string())?;
        // Les adresses utiles (locales, STUN) arrivent en moins d'une seconde ; la fin de collecte
        // n'est pas toujours signalée : on n'attend pas plus.
        let _ = tokio::time::timeout(Duration::from_secs(3), gathered_rx.recv()).await;
        let local = pc
            .local_description()
            .await
            .ok_or("pas de description locale")?;
        let answer = serde_json::json!({ "type": "answer", "sdp": local.sdp }).to_string();
        http.post(format!("{}/mycel/nodes/rtc/answer", crate::config::api()))
            .timeout(Duration::from_secs(15))
            .json(
                &serde_json::json!({ "node": node, "secret": secret, "id": id, "answer": answer }),
            )
            .send()
            .await
            .map_err(|e| e.to_string())?
            .error_for_status()
            .map_err(|e| e.to_string())?;
        let dc = tokio::time::timeout(Duration::from_secs(30), dc_rx.recv())
            .await
            .map_err(|_| "le navigateur n'a pas ouvert de canal")?
            .ok_or("canal fermé")?;
        pipe(&relay, dc).await
    }
    .await;
    let _ = pc.close().await;
    drop(permit);
    result
}

/// Canal de données ↔ relais de garde.
async fn pipe(relay: &Relay, dc: Arc<dyn DataChannel>) -> Result<(), String> {
    // Les événements du canal (messages, fermeture) arrivent par `poll` : relus dans une tâche.
    let (msg_tx, mut msg_rx) = mpsc::unbounded_channel::<BytesMut>();
    let (closed_tx, mut closed_rx) = mpsc::channel::<()>(1);
    {
        let dc = dc.clone();
        tokio::spawn(async move {
            while let Some(event) = dc.poll().await {
                match event {
                    DataChannelEvent::OnMessage(m) => {
                        if msg_tx.send(m.data).is_err() {
                            break;
                        }
                    }
                    DataChannelEvent::OnClose => break,
                    _ => {}
                }
            }
            let _ = closed_tx.send(()).await;
        });
    }
    // Premier message : le relais de garde choisi par le navigateur.
    let first = tokio::time::timeout(Duration::from_secs(20), msg_rx.recv())
        .await
        .map_err(|_| "pas de premier message")?
        .ok_or("canal fermé")?;
    let target = std::str::from_utf8(&first)
        .ok()
        .and_then(|t| t.strip_prefix("relay="))
        .and_then(|a| a.trim().parse::<SocketAddrV4>().ok())
        .ok_or("premier message invalide")?;
    if !relay.is_guard(&target).await {
        return Err("pas un relais de garde Tor".into());
    }
    let tcp = tokio::time::timeout(Duration::from_secs(10), TcpStream::connect(target))
        .await
        .map_err(|_| "relais de garde injoignable")?
        .map_err(|e| e.to_string())?;
    let _ = tcp.set_nodelay(true);
    let (mut tcp_read, mut tcp_write) = tcp.into_split();
    relay.stats.active.fetch_add(1, Ordering::Relaxed);
    relay.stats.total.fetch_add(1, Ordering::Relaxed);

    let up = async {
        loop {
            tokio::select! {
                m = msg_rx.recv() => {
                    let Some(data) = m else { break };
                    relay.stats.bytes.fetch_add(data.len() as u64, Ordering::Relaxed);
                    if tcp_write.write_all(&data).await.is_err() {
                        break;
                    }
                }
                _ = closed_rx.recv() => break,
            }
        }
        let _ = tcp_write.shutdown().await;
    };
    let down = async {
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            match tcp_read.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    relay.stats.bytes.fetch_add(n as u64, Ordering::Relaxed);
                    // `send` attend lui-même de la place dans le tampon (contre-pression).
                    if dc.send(BytesMut::from(&buf[..n])).await.is_err() {
                        break;
                    }
                }
            }
        }
    };
    tokio::select! {
        _ = up => {}
        _ = down => {}
    }
    relay.stats.active.fetch_sub(1, Ordering::Relaxed);
    let _ = dc.close().await;
    Ok(())
}
