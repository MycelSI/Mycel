//! Mycel: a Mycel node, reached over a plain WebSocket.
//!
//! The node relays the WebSocket's binary messages to the ORPort of a public Tor guard picked by
//! the client (`?relay=ip:port`), byte for byte. The Tor link TLS runs inside, end to end with the
//! guard, whose identity is checked in the handshake (the node sees only TLS records):
//!
//!   WebSocket (wss://node/tor?relay=…) → TLS (Tor link) → Tor protocol
//!
//! No Turbo/KCP/SMUX: unlike Snowflake there is no browser proxy in between to hop across.

use crate::error::{Result, TorError};
use crate::websocket::WebSocketStream;
use futures::{AsyncRead, AsyncWrite};
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
#[cfg(target_arch = "wasm32")]
use tracing::info;

#[cfg(target_arch = "wasm32")]
use subtle_tls::{TlsConfig, TlsConnector, TlsStream};

/// Mycel: transport under the Tor link TLS (WebSocket in direct mode, WebRTC data channel in
/// WebRTC mode).
#[cfg(target_arch = "wasm32")]
trait Transport: AsyncRead + AsyncWrite + Unpin {}
#[cfg(target_arch = "wasm32")]
impl<T: AsyncRead + AsyncWrite + Unpin> Transport for T {}

pub struct MycelNodeStream {
    #[cfg(target_arch = "wasm32")]
    tls: TlsStream<Box<dyn Transport>>,
    #[cfg(not(target_arch = "wasm32"))]
    _never: std::convert::Infallible,
}

// Safety: WASM is single-threaded
unsafe impl Send for MycelNodeStream {}

impl MycelNodeStream {
    #[cfg(target_arch = "wasm32")]
    pub async fn connect(url: &str) -> Result<Self> {
        info!("Connecting to Mycel node bridge: {}", url);
        let ws = WebSocketStream::connect(url).await?;
        let stream = Self::tls(Box::new(ws)).await?;
        info!("Mycel node bridge connected: WebSocket → TLS");
        Ok(stream)
    }

    /// Mycel: a node in WebRTC mode, introduced by Mycel (`signal_url`); `target` is the Tor
    /// guard (ip:port) the node relays to.
    #[cfg(target_arch = "wasm32")]
    pub async fn connect_rtc(signal_url: &str, stun_url: Option<&str>, target: &str) -> Result<Self> {
        info!("Connecting to a Mycel node over WebRTC");
        let first = format!("relay={target}");
        let rtc = crate::webrtc_stream::WebRtcStream::connect_mycel(
            signal_url,
            stun_url,
            first.as_bytes(),
        )
        .await?;
        let stream = Self::tls(Box::new(rtc)).await?;
        info!("Mycel node connected: WebRTC → TLS");
        Ok(stream)
    }

    #[cfg(target_arch = "wasm32")]
    async fn tls(transport: Box<dyn Transport>) -> Result<Self> {
        let connector = TlsConnector::with_config(TlsConfig {
            skip_verification: true, // Tor link certs are self-signed, checked via CERTS cells
            alpn_protocols: vec![],
            ..Default::default()
        });
        let tls = connector
            .connect(transport, "www.example.com")
            .await
            .map_err(|e| TorError::tls(format!("TLS handshake failed: {}", e)))?;
        Ok(Self { tls })
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub async fn connect_rtc(
        _signal_url: &str,
        _stun_url: Option<&str>,
        _target: &str,
    ) -> Result<Self> {
        Err(TorError::Internal(
            "Mycel node bridges are only available in WASM".to_string(),
        ))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub async fn connect(_url: &str) -> Result<Self> {
        let _ = std::any::type_name::<WebSocketStream>();
        Err(TorError::Internal(
            "Mycel node bridges are only available in WASM".to_string(),
        ))
    }
}

impl tor_rtcompat::StreamOps for MycelNodeStream {}

impl tor_rtcompat::CertifiedConn for MycelNodeStream {
    fn peer_certificate(&self) -> io::Result<Option<Vec<u8>>> {
        #[cfg(target_arch = "wasm32")]
        return Ok(self.tls.peer_certificate().map(|c| c.to_vec()));
        #[cfg(not(target_arch = "wasm32"))]
        match self._never {}
    }

    fn export_keying_material(
        &self,
        len: usize,
        _label: &[u8],
        _context: Option<&[u8]>,
    ) -> io::Result<Vec<u8>> {
        Ok(vec![0u8; len])
    }
}

impl AsyncRead for MycelNodeStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        #[cfg(target_arch = "wasm32")]
        return Pin::new(&mut self.tls).poll_read(cx, buf);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = (cx, buf);
            match self._never {}
        }
    }
}

impl AsyncWrite for MycelNodeStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        #[cfg(target_arch = "wasm32")]
        return Pin::new(&mut self.tls).poll_write(cx, buf);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = (cx, buf);
            match self._never {}
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        #[cfg(target_arch = "wasm32")]
        return Pin::new(&mut self.tls).poll_flush(cx);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = cx;
            match self._never {}
        }
    }

    fn poll_close(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        #[cfg(target_arch = "wasm32")]
        return Pin::new(&mut self.tls).poll_close(cx);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = cx;
            match self._never {}
        }
    }
}
