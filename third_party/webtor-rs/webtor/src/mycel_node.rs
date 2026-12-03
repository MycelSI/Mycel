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

pub struct MycelNodeStream {
    #[cfg(target_arch = "wasm32")]
    tls: TlsStream<WebSocketStream>,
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
        let connector = TlsConnector::with_config(TlsConfig {
            skip_verification: true, // Tor link certs are self-signed, checked via CERTS cells
            alpn_protocols: vec![],
            ..Default::default()
        });
        let tls = connector
            .connect(ws, "www.example.com")
            .await
            .map_err(|e| TorError::tls(format!("TLS handshake failed: {}", e)))?;
        info!("Mycel node bridge connected: WebSocket → TLS");
        Ok(Self { tls })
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
