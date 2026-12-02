//! Async KCP stream wrapper
//!
//! This module provides an async wrapper around the `kcp` crate that works
//! with any AsyncRead + AsyncWrite transport (not just UDP sockets).
//!
//! KCP provides reliable, ordered delivery over an unreliable transport.
//!
//! Data flow:
//! - send() -> snd_queue -> update() -> flush() -> output -> transport
//! - transport -> input() -> rcv_buf -> recv() -> application

use crate::error::{Result, TorError};
use crate::time::Instant;
use futures::{AsyncRead, AsyncWrite, AsyncWriteExt};
use kcp::Kcp;
use std::io::{self, Write};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Duration;
use tracing::{debug, trace};

/// Output buffer that collects data from KCP for sending
/// KCP output: one entry per packet. Mycel: packets are kept apart (upstream glued them
/// together), because the Turbo layer frames each write as one packet and the bridge rejects a
/// "packet" made of several.
#[derive(Clone)]
struct OutputBuffer {
    data: Arc<Mutex<std::collections::VecDeque<Vec<u8>>>>,
}

impl OutputBuffer {
    fn new() -> Self {
        Self {
            data: Arc::new(Mutex::new(std::collections::VecDeque::new())),
        }
    }

    fn take(&self) -> std::collections::VecDeque<Vec<u8>> {
        let mut data = self.data.lock().unwrap();
        std::mem::take(&mut *data)
    }

    #[allow(dead_code)]
    fn is_empty(&self) -> bool {
        self.data.lock().unwrap().is_empty()
    }
}

impl Write for OutputBuffer {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.data.lock().unwrap().push_back(buf.to_vec());
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// KCP configuration
#[derive(Debug, Clone)]
pub struct KcpConfig {
    /// Conversation ID (must match on both ends)
    pub conv: u32,
    /// Enable nodelay mode for faster retransmission
    pub nodelay: bool,
    /// Update interval in milliseconds
    pub interval: i32,
    /// Fast resend trigger (0 = off, 2 = on duplicate ACK)
    pub resend: i32,
    /// Disable congestion control
    pub nc: bool,
    /// Send window size
    pub snd_wnd: u16,
    /// Receive window size
    pub rcv_wnd: u16,
}

impl Default for KcpConfig {
    fn default() -> Self {
        Self {
            conv: 0,
            // Match Snowflake Go client settings:
            // conn.SetNoDelay(0, 0, 0, 1) means:
            // nodelay=0 (default), interval=0 (default 100ms), resend=0 (off), nc=1 (congestion off)
            nodelay: false,
            interval: 100, // Default KCP interval
            resend: 0,     // No fast resend
            nc: true,      // Disable congestion control (nc=1 in Go)
            snd_wnd: 128,
            rcv_wnd: 128,
        }
    }
}

/// Async KCP stream
pub struct KcpStream<S> {
    kcp: Kcp<OutputBuffer>,
    output: OutputBuffer,
    transport: S,
    #[allow(dead_code)]
    read_buffer: Vec<u8>,
    #[allow(dead_code)]
    recv_buffer: Vec<u8>,
    start_time: Instant,
    #[allow(dead_code)]
    last_update: u32,
    waker: Option<Waker>,
    /// KCP packets not yet taken by the transport (Mycel: whole packets, in order).
    pending_write: std::collections::VecDeque<Vec<u8>>,
    /// Mycel: a wake-up for the next KCP update is already scheduled.
    tick_armed: Arc<std::sync::atomic::AtomicBool>,
}

impl<S> KcpStream<S> {
    pub fn new(transport: S, config: KcpConfig) -> Self {
        let output = OutputBuffer::new();
        // Use stream mode like Snowflake Go client (SetStreamMode(true))
        let mut kcp = Kcp::new_stream(config.conv, output.clone());

        // Configure KCP to match Snowflake Go client settings
        kcp.set_nodelay(config.nodelay, config.interval, config.resend, config.nc);
        kcp.set_wndsize(config.snd_wnd, config.rcv_wnd);

        Self {
            kcp,
            output,
            transport,
            read_buffer: Vec::with_capacity(4096),
            recv_buffer: vec![0u8; 65536],
            start_time: Instant::now(),
            last_update: 0,
            waker: None,
            pending_write: std::collections::VecDeque::new(),
            tick_armed: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    fn current_ms(&self) -> u32 {
        self.start_time.elapsed().as_millis() as u32
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> KcpStream<S> {
    /// Update KCP state and flush pending data
    async fn update_and_flush(&mut self) -> Result<()> {
        let current = self.current_ms();

        // Update KCP (handles retransmission, ACKs, etc.)
        self.kcp
            .update(current)
            .map_err(|e| TorError::Protocol(format!("KCP update error: {:?}", e)))?;

        self.last_update = current;

        // Flush output to transport
        self.flush_output().await?;

        Ok(())
    }

    /// Flush KCP output buffer to transport
    async fn flush_output(&mut self) -> Result<()> {
        let packets = self.output.take();
        if !packets.is_empty() {
            for packet in packets {
                trace!("KCP sending {} bytes to transport", packet.len());
                self.transport
                    .write_all(&packet)
                    .await
                    .map_err(|e| TorError::Network(format!("KCP transport write error: {}", e)))?;
            }
            self.transport
                .flush()
                .await
                .map_err(|e| TorError::Network(format!("KCP transport flush error: {}", e)))?;
        }
        Ok(())
    }

    /// Process incoming data from transport
    async fn process_input(&mut self) -> Result<bool> {
        // Try to read from transport
        let mut temp = [0u8; 4096];

        // Non-blocking read attempt using poll
        let n = match futures::future::poll_fn(|cx| {
            Pin::new(&mut self.transport).poll_read(cx, &mut temp)
        })
        .await
        {
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(false),
            Err(e) => {
                return Err(TorError::Network(format!(
                    "KCP transport read error: {}",
                    e
                )))
            }
        };

        if n == 0 {
            return Ok(false); // EOF
        }

        trace!("KCP received {} bytes from transport", n);

        // Feed to KCP
        self.kcp
            .input(&temp[..n])
            .map_err(|e| TorError::Protocol(format!("KCP input error: {:?}", e)))?;

        Ok(true)
    }

    /// Send data through KCP
    pub async fn send(&mut self, data: &[u8]) -> Result<usize> {
        let sent = self
            .kcp
            .send(data)
            .map_err(|e| TorError::Protocol(format!("KCP send error: {:?}", e)))?;

        // Immediately try to flush
        self.update_and_flush().await?;

        Ok(sent)
    }

    /// Receive data from KCP
    pub async fn recv(&mut self, buf: &mut [u8]) -> Result<usize> {
        loop {
            // Try to receive from KCP
            match self.kcp.recv(buf) {
                Ok(n) => return Ok(n),
                Err(kcp::Error::RecvQueueEmpty) => {
                    // Need more data - process input and update
                }
                Err(e) => return Err(TorError::Protocol(format!("KCP recv error: {:?}", e))),
            }

            // Process any incoming data
            self.process_input().await?;

            // Update KCP state
            self.update_and_flush().await?;

            // Check how long until next update
            let check = self.kcp.check(self.current_ms());
            if check > 0 {
                // Wait a bit before trying again
                #[cfg(not(target_arch = "wasm32"))]
                tokio::time::sleep(Duration::from_millis(check.min(10) as u64)).await;

                #[cfg(target_arch = "wasm32")]
                {
                    use crate::wasm_runtime::WasmRuntime;
                    use tor_rtcompat::SleepProvider;
                    let runtime = WasmRuntime::new();
                    runtime
                        .sleep(Duration::from_millis(check.min(10) as u64))
                        .await;
                }
            }
        }
    }
}

/// Mycel: longest wait between two KCP updates while waiting for data (ms).
const MAX_TICK_MS: u32 = 50;
/// Mycel: data queued in KCP beyond which writes wait (segments).
const SEND_BACKLOG: usize = 256;

fn kcp_err<E: std::fmt::Debug>(what: &'static str) -> impl FnOnce(E) -> io::Error {
    move |e| io::Error::new(io::ErrorKind::Other, format!("KCP {what} error: {e:?}"))
}

impl<S: AsyncWrite + Unpin> KcpStream<S> {
    /// Mycel: runs KCP (ACKs, window updates, retransmissions) and writes everything it produced.
    /// Bytes the transport cannot take yet stay in `pending_write`: nothing is dropped
    /// (upstream dropped ACKs on a partial or pending write, and only ran KCP when data arrived,
    /// so a download stalled as soon as the bridge waited for our ACKs).
    fn pump(&mut self, cx: &mut Context<'_>) -> io::Result<()> {
        let now = self.current_ms();
        self.kcp.update(now).map_err(kcp_err("update"))?;
        let out = self.output.take();
        self.pending_write.extend(out);
        while let Some(packet) = self.pending_write.front() {
            match Pin::new(&mut self.transport).poll_write(cx, packet) {
                Poll::Ready(Ok(n)) if n == packet.len() => {
                    self.pending_write.pop_front();
                }
                Poll::Ready(Ok(_)) => return Err(io::ErrorKind::WriteZero.into()),
                Poll::Ready(Err(e)) => return Err(e),
                Poll::Pending => break,
            }
        }
        if self.pending_write.is_empty() {
            let _ = Pin::new(&mut self.transport).poll_flush(cx);
        }
        Ok(())
    }

    /// Mycel: wakes the task when KCP next needs to run, even if no data arrives meanwhile.
    fn schedule_tick(&mut self, cx: &Context<'_>) {
        use std::sync::atomic::Ordering;
        if self.tick_armed.swap(true, Ordering::AcqRel) {
            return;
        }
        let now = self.current_ms();
        let delay = self.kcp.check(now).saturating_sub(now).clamp(1, MAX_TICK_MS);
        let waker = cx.waker().clone();
        let armed = self.tick_armed.clone();
        let fire = move || {
            armed.store(false, Ordering::Release);
            waker.wake();
        };
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_futures::spawn_local(async move {
            gloo_timers::future::TimeoutFuture::new(delay).await;
            fire();
        });
        #[cfg(not(target_arch = "wasm32"))]
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(delay as u64)).await;
            fire();
        });
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncRead for KcpStream<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        self.waker = Some(cx.waker().clone());
        let this = &mut *self;
        this.pump(cx)?;
        let mut temp = [0u8; 4096];
        loop {
            match this.kcp.recv(buf) {
                Ok(n) => {
                    // The window we just freed is announced with the next update.
                    this.pump(cx)?;
                    this.schedule_tick(cx);
                    return Poll::Ready(Ok(n));
                }
                Err(kcp::Error::RecvQueueEmpty) => {}
                Err(e) => return Poll::Ready(Err(kcp_err("recv")(e))),
            }
            match Pin::new(&mut this.transport).poll_read(cx, &mut temp) {
                Poll::Ready(Ok(0)) => {
                    debug!("KCP read: transport EOF");
                    return Poll::Ready(Ok(0));
                }
                Poll::Ready(Ok(n)) => {
                    this.kcp.input(&temp[..n]).map_err(kcp_err("input"))?;
                    // ACK at once: the bridge stops sending when its window is full.
                    this.kcp.flush_ack().map_err(kcp_err("ack"))?;
                    this.pump(cx)?;
                }
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Pending => {
                    this.schedule_tick(cx);
                    return Poll::Pending;
                }
            }
        }
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for KcpStream<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = &mut *self;
        // Backpressure without losing anything: data is accepted (once) only when KCP has room.
        if this.kcp.wait_snd() > SEND_BACKLOG {
            this.pump(cx)?;
            this.schedule_tick(cx);
            return Poll::Pending;
        }
        let n = this.kcp.send(buf).map_err(kcp_err("send"))?;
        // `flush` refuses to run before `update` (NeedUpdate).
        let now = this.current_ms();
        this.kcp.update(now).map_err(kcp_err("update"))?;
        this.kcp.flush().map_err(kcp_err("flush"))?;
        this.pump(cx)?;
        if !this.pending_write.is_empty() {
            this.schedule_tick(cx);
        }
        Poll::Ready(Ok(n))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        // `flush` refuses to run before `update` (NeedUpdate).
        let now = this.current_ms();
        this.kcp.update(now).map_err(kcp_err("update"))?;
        this.kcp.flush().map_err(kcp_err("flush"))?;
        this.pump(cx)?;
        if !this.pending_write.is_empty() {
            this.schedule_tick(cx);
            return Poll::Pending;
        }
        Pin::new(&mut this.transport).poll_flush(cx)
    }

    fn poll_close(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.as_mut().poll_flush(cx) {
            Poll::Ready(Ok(())) => {}
            Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
            Poll::Pending => return Poll::Pending,
        }
        Pin::new(&mut self.transport).poll_close(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_kcp_config_default() {
        let config = KcpConfig::default();
        // Match Snowflake Go settings: nodelay=false, interval=100, nc=true
        assert!(!config.nodelay);
        assert_eq!(config.interval, 100);
        assert!(config.nc);
    }

    #[test]
    fn test_output_buffer() {
        let mut buf = OutputBuffer::new();
        buf.write_all(b"hello").unwrap();
        buf.write_all(b" world").unwrap();

        let packets = buf.take();
        assert_eq!(packets, vec![b"hello".to_vec(), b" world".to_vec()]);
        assert!(buf.is_empty());
    }
}
