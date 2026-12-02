//! Directory management and consensus fetching

use crate::error::{Result, TorError};
use crate::relay::{Relay, RelayManager};
use crate::time::system_time_now;
use futures::{AsyncReadExt, AsyncWriteExt};
use std::collections::HashMap;
use std::io::Read;
use std::sync::Arc;
use tokio::sync::RwLock;
use tor_checkable::{ExternallySigned, SelfSigned, Timebound};
use tor_llcrypto::pk::rsa::RsaIdentity;
use tor_netdoc::doc::authcert::AuthCert;
use tor_netdoc::doc::microdesc::MicrodescReader;
use tor_netdoc::doc::netstatus::{MdConsensus, RelayWeight};
use tor_netdoc::AllowAnnotations;
use tor_proto::channel::Channel;
use tor_proto::client::circuit::TimeoutEstimator;
use tracing::{error, info, warn};

/// Where the consensus files are served (Mycel: set by the page with `setConsensusUrl`).
/// Whoever serves them cannot cheat: the consensus must carry valid signatures from a majority
/// of the Tor directory authorities, and every microdescriptor must match a digest listed in it.
static CONSENSUS_BASE_URL: std::sync::RwLock<Option<String>> = std::sync::RwLock::new(None);

/// Mycel: a directory as raw texts (consensus, microdescriptors, authority certificates).
pub type DirectoryTexts = (String, String, String);

/// Mycel: the last directory that passed verification (the page may keep it for next time),
/// and one handed over by the page (verified again before use).
static LAST_DIRECTORY: std::sync::RwLock<Option<DirectoryTexts>> = std::sync::RwLock::new(None);
static PRELOADED: std::sync::RwLock<Option<DirectoryTexts>> = std::sync::RwLock::new(None);

/// Mycel: the last verified directory, if any.
pub fn last_directory() -> Option<DirectoryTexts> {
    LAST_DIRECTORY.read().ok().and_then(|d| d.clone())
}

/// Mycel: a directory kept by the page from an earlier visit, to try before the bridge.
pub fn set_preloaded_directory(texts: DirectoryTexts) {
    if let Ok(mut p) = PRELOADED.write() {
        *p = Some(texts);
    }
}

/// Mycel: whether a consensus URL is configured. Without one, the directory is fetched from the
/// bridge itself, over the Tor channel: no server learns the user's address.
pub fn consensus_url_is_set() -> bool {
    CONSENSUS_BASE_URL.read().map(|u| u.is_some()).unwrap_or(false)
}

/// Sets the base URL of `consensus.txt.br`, `microdescriptors.txt.br` and
/// `authority-certs.txt.br`.
pub fn set_consensus_base_url(url: &str) {
    if let Ok(mut u) = CONSENSUS_BASE_URL.write() {
        *u = Some(url.trim_end_matches('/').to_string());
    }
}

/// Tor directory authorities (v3 identity fingerprints), as in Arti's `tor-dircommon`.
const AUTHORITY_V3_IDS: &[&str] = &[
    "27102BC123E7AF1D4741AE047E160C91ADC76B21", // bastet
    "0232AF901C31A04EE9848595AF9BB7620D4C5B2E", // dannenberg
    "E8A9C45EDE6D711294FADF8E7951F4DE6CA56B58", // dizum
    "70849B868D606BAECFB6128C5E3D782029AA394F", // faravahar
    "ED03BB616EB2F60BEC80151114BB25CEF515B226", // gabelmoo
    "23D15D965BC35114467363C165C4F724B64B4F66", // longclaw
    "49015F787433103580E3B66A1707A00E60F2D15B", // maatuska
    "F533C81CEF0BC0267857C99B2F471ADF249FA232", // moria1
    "2F3DF9CA0E5D36F2685A2DA67184EB8DCB8CBA8C", // tor26
];

/// Tolerance on the consensus lifetime: clocks drift, and a consensus stays usable for a few
/// hours after `valid-until` (Arti tolerates far more). An older one is refused: it may list
/// relays since removed for misbehaving.
const CONSENSUS_PRE_TOLERANCE: std::time::Duration = std::time::Duration::from_secs(3600);
const CONSENSUS_POST_TOLERANCE: std::time::Duration = std::time::Duration::from_secs(6 * 3600);
/// Tolerance on authority certificates, as for the consensus.
const CERT_TOLERANCE: std::time::Duration = std::time::Duration::from_secs(24 * 3600);
/// Share of the usable relays (Fast, Running, Valid) whose microdescriptor must be present: a
/// server that withheld most of them would choose our paths.
const MIN_MICRODESC_COVERAGE: f64 = 0.9;

fn authority_ids() -> Vec<RsaIdentity> {
    AUTHORITY_V3_IDS
        .iter()
        .filter_map(|h| RsaIdentity::from_hex(h))
        .collect()
}

/// Authority certificates that are well signed, current and belong to a known authority.
fn verified_authority_certs(text: &str, now: std::time::SystemTime) -> Vec<AuthCert> {
    let authorities = authority_ids();
    let Ok(iter) = AuthCert::parse_multiple(text) else {
        return Vec::new();
    };
    iter.flatten()
        .filter_map(|unchecked| {
            let cert = unchecked
                .check_signature()
                .ok()?
                .extend_tolerance(CERT_TOLERANCE)
                .extend_pre_tolerance(CERT_TOLERANCE)
                .check_valid_at(&now)
                .ok()?;
            authorities.contains(cert.id_fingerprint()).then_some(cert)
        })
        .collect()
}

/// Parses a microdescriptor consensus and checks it the way Arti does: current, claimed to be
/// signed by more than half of the known authorities, and actually signed by them.
fn validate_consensus(consensus_text: &str, certs_text: &str) -> Result<MdConsensus> {
    let now = system_time_now();
    let (_, _, unchecked) = MdConsensus::parse(consensus_text)
        .map_err(|e| TorError::serialization(format!("Failed to parse consensus: {}", e)))?;
    let timely = unchecked
        .extend_tolerance(CONSENSUS_POST_TOLERANCE)
        .extend_pre_tolerance(CONSENSUS_PRE_TOLERANCE)
        .check_valid_at(&now)
        .map_err(|e| TorError::ConsensusFetch(format!("Consensus is not current: {}", e)))?;
    let authorities = authority_ids();
    let unvalidated = timely.set_n_authorities(authorities.len() as u16);
    let refs: Vec<&RsaIdentity> = authorities.iter().collect();
    if !unvalidated.authorities_are_correct(&refs) {
        return Err(TorError::ConsensusFetch(
            "Consensus is not signed by the Tor directory authorities".into(),
        ));
    }
    let certs = verified_authority_certs(certs_text, now);
    let consensus = unvalidated.check_signature(&certs).map_err(|e| {
        TorError::ConsensusFetch(format!(
            "Consensus signatures do not verify ({} authority certificates): {}",
            certs.len(),
            e
        ))
    })?;
    info!(
        "Consensus verified: signed by the Tor directory authorities ({} certificates)",
        certs.len()
    );
    Ok(consensus)
}

/// Directory manager for handling network documents
pub struct DirectoryManager {
    pub relay_manager: Arc<RwLock<RelayManager>>,
}

impl DirectoryManager {
    pub fn new(relay_manager: Arc<RwLock<RelayManager>>) -> Self {
        Self { relay_manager }
    }

    /// Load relays from cached consensus data fetched from static URL.
    /// This is used for WASM builds where we can't fetch consensus before establishing a circuit.
    #[cfg(target_arch = "wasm32")]
    pub async fn load_cached_consensus(&self) -> Result<()> {
        info!("Fetching cached consensus from static URL...");
        let base = CONSENSUS_BASE_URL
            .read()
            .ok()
            .and_then(|u| u.clone())
            .ok_or_else(|| TorError::Internal("Consensus URL not set".into()))?;

        // Fetch brotli-compressed consensus
        let consensus_url = format!("{}/consensus.txt.br", base);
        let consensus_bytes = fetch_url(&consensus_url)
            .await
            .map_err(|e| TorError::Internal(format!("Failed to fetch cached consensus: {}", e)))?;
        info!(
            "Fetched compressed consensus: {} bytes",
            consensus_bytes.len()
        );

        let consensus_body = decompress_brotli(&consensus_bytes)
            .map_err(|e| TorError::Internal(format!("Failed to decompress consensus: {}", e)))?;
        info!("Decompressed consensus: {} bytes", consensus_body.len());

        // Fetch brotli-compressed microdescriptors
        let microdescs_url = format!("{}/microdescriptors.txt.br", base);
        let microdescs_bytes = fetch_url(&microdescs_url).await.map_err(|e| {
            TorError::Internal(format!("Failed to fetch cached microdescriptors: {}", e))
        })?;
        info!(
            "Fetched compressed microdescriptors: {} bytes",
            microdescs_bytes.len()
        );

        let microdescs_body = decompress_brotli(&microdescs_bytes).map_err(|e| {
            TorError::Internal(format!("Failed to decompress microdescriptors: {}", e))
        })?;
        info!(
            "Decompressed microdescriptors: {} bytes",
            microdescs_body.len()
        );

        let certs_bytes = fetch_url(&format!("{}/authority-certs.txt.br", base))
            .await
            .map_err(|e| {
                TorError::Internal(format!("Failed to fetch authority certificates: {}", e))
            })?;
        let certs_body = decompress_brotli(&certs_bytes).map_err(|e| {
            TorError::Internal(format!("Failed to decompress authority certificates: {}", e))
        })?;

        // Parse, verify and process
        self.process_consensus_data(&consensus_body, &microdescs_body, &certs_body)
            .await
    }

    /// Load relays from cached consensus - native version (not implemented, use fetch_and_process_consensus)
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn load_cached_consensus(&self) -> Result<()> {
        // For native builds, we don't pre-load cached consensus
        // The circuit will be created after fetching fresh consensus via the Tor network
        info!("Native build: skipping cached consensus (will fetch fresh via Tor)");
        Ok(())
    }

    /// Process consensus and microdescriptor data into relays
    #[cfg(target_arch = "wasm32")]
    async fn process_consensus_data(
        &self,
        consensus_body: &str,
        microdescs_body: &str,
        certs_body: &str,
    ) -> Result<()> {
        info!("Parsing consensus...");
        // Mycel: the consensus decides which relays carry our traffic. It is only used once it
        // is current and verified against the Tor directory authorities (upstream skipped both).
        let consensus = validate_consensus(consensus_body, certs_body)?;
        let relays = relays_from_consensus(&consensus, microdescs_body)?;
        let count = relays.len();
        self.relay_manager.write().await.update_relays(relays);
        info!("Loaded {} relays from cached consensus", count);
        Ok(())
    }

    pub async fn fetch_and_process_consensus(&self, channel: Arc<Channel>) -> Result<()> {
        let consensus_body = self.fetch_consensus_body(channel.clone()).await?;
        let certs_body = self
            .fetch_dir_document(channel.clone(), "/tor/keys/all.z")
            .await?;

        info!("Parsing full consensus");
        // Mycel: verified like the cached one (upstream only checked the dates).
        let consensus = validate_consensus(&consensus_body, &certs_body)?;

        // Only the relays we may use (Fast): the others are never chosen.
        let digests: Vec<[u8; 32]> = consensus
            .relays()
            .iter()
            .filter(|r| r.is_flagged_fast())
            .map(|r| *r.md_digest())
            .collect();
        info!("Got {} microdescriptor digests", digests.len());

        let microdescs_body = self.fetch_microdescriptors_body(channel, &digests).await?;
        info!(
            "Fetched microdescriptors body: {} bytes",
            microdescs_body.len()
        );

        let relays = relays_from_consensus(&consensus, &microdescs_body)?;
        let count = relays.len();
        self.relay_manager.write().await.update_relays(relays);
        info!("Updated RelayManager with {} relays", count);
        if let Ok(mut last) = LAST_DIRECTORY.write() {
            *last = Some((consensus_body, microdescs_body, certs_body));
        }
        Ok(())
    }

    /// Mycel: uses the directory handed over by the page, if it still verifies (signatures,
    /// dates, coverage). Returns false when there is none or it is no longer valid.
    pub async fn load_preloaded(&self) -> bool {
        let Some((consensus_body, microdescs_body, certs_body)) =
            PRELOADED.write().ok().and_then(|mut p| p.take())
        else {
            return false;
        };
        let relays = match validate_consensus(&consensus_body, &certs_body)
            .and_then(|c| relays_from_consensus(&c, &microdescs_body))
        {
            Ok(r) => r,
            Err(e) => {
                warn!("Saved Tor directory not usable, fetching a fresh one: {}", e);
                return false;
            }
        };
        let count = relays.len();
        self.relay_manager.write().await.update_relays(relays);
        info!("Loaded {} relays from the saved directory", count);
        if let Ok(mut last) = LAST_DIRECTORY.write() {
            *last = Some((consensus_body, microdescs_body, certs_body));
        }
        true
    }

    async fn fetch_consensus_body(&self, channel: Arc<Channel>) -> Result<String> {
        self.fetch_dir_document(channel, "/tor/status-vote/current/consensus-microdesc.z")
            .await
    }

    /// Fetches a directory document from the bridge over a one-hop directory circuit.
    async fn fetch_dir_document(&self, channel: Arc<Channel>, path: &str) -> Result<String> {
        info!("Fetching {} from bridge...", path);

        // 1. Create 1-hop circuit (tunnel)
        let (pending_tunnel, reactor) = channel
            .new_tunnel(
                Arc::new(crate::circuit::SimpleTimeoutEstimator) as Arc<dyn TimeoutEstimator>
            )
            .await
            .map_err(|e| {
                TorError::Internal(format!("Failed to create pending tunnel for dir: {}", e))
            })?;

        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_futures::spawn_local(async move {
            if let Err(e) = reactor.run().await {
                error!("Dir circuit reactor finished with error: {}", e);
            }
        });

        #[cfg(not(target_arch = "wasm32"))]
        tokio::spawn(async move {
            if let Err(e) = reactor.run().await {
                error!("Dir circuit reactor finished with error: {}", e);
            }
        });

        let params = crate::circuit::make_circ_params()?;
        let tunnel = pending_tunnel
            .create_firsthop_fast(params)
            .await
            .map_err(|e| TorError::Internal(format!("Failed to create dir circuit: {}", e)))?;

        // 2. Open directory stream
        let tunnel_arc = Arc::new(tunnel);
        let mut stream = tunnel_arc
            .begin_dir_stream()
            .await
            .map_err(|e| TorError::Internal(format!("Failed to begin dir stream: {}", e)))?;

        // 3. Send HTTP GET request for the document
        let request = format!(
            "GET {} HTTP/1.0\r\n\
             Host: directory\r\n\
             Connection: close\r\n\
             \r\n",
            path
        );

        stream
            .write_all(request.as_bytes())
            .await
            .map_err(|e| TorError::Network(format!("Failed to write dir request: {}", e)))?;
        stream
            .flush()
            .await
            .map_err(|e| TorError::Network(format!("Failed to flush dir request: {}", e)))?;

        // 4. Read response
        let mut response = Vec::new();
        stream
            .read_to_end(&mut response)
            .await
            .map_err(|e| TorError::Network(format!("Failed to read dir response: {}", e)))?;

        info!("Received {} response: {} bytes", path, response.len());

        // 5. Process response
        let body_start = response
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .map(|i| i + 4)
            .unwrap_or(0);

        dir_body(&response[body_start..], path.ends_with(".z"))
    }

    /// Mycel: microdescriptors from the bridge, compressed, over one directory circuit with one
    /// request at a time (measured 2026-12-02: two circuits, several streams on one circuit, or
    /// requests of more than 256 digests all made the Snowflake bridge drop the circuit).
    async fn fetch_microdescriptors_body(
        &self,
        channel: Arc<Channel>,
        digests: &[[u8; 32]],
    ) -> Result<String> {
        use base64::Engine;
        const CHUNK_SIZE: usize = 256;
        const CIRCUITS: usize = 1;

        let paths: Vec<String> = digests
            .chunks(CHUNK_SIZE)
            .map(|chunk| {
                let ids: Vec<String> = chunk
                    .iter()
                    .map(|d| base64::engine::general_purpose::STANDARD_NO_PAD.encode(d))
                    .collect();
                // Directory servers want base64 digests (upstream sent hex); compressed reply.
                format!("/tor/micro/d/{}.z", ids.join("-"))
            })
            .collect();
        info!(
            "Fetching {} microdescriptors from the bridge ({} requests, {} circuits)...",
            digests.len(),
            paths.len(),
            CIRCUITS
        );
        let mut shares: Vec<Vec<String>> = vec![Vec::new(); CIRCUITS];
        for (i, path) in paths.into_iter().enumerate() {
            shares[i % CIRCUITS].push(path);
        }
        let bodies = futures::future::try_join_all(
            shares
                .into_iter()
                .map(|share| Self::fetch_dir_paths(channel.clone(), share)),
        )
        .await?;
        let combined: String = bodies.concat();
        info!("Fetched all microdescriptors: {} bytes total", combined.len());
        Ok(combined)
    }

    /// Mycel: fetches compressed directory documents one after the other over one new
    /// directory circuit to the bridge.
    async fn fetch_dir_paths(channel: Arc<Channel>, paths: Vec<String>) -> Result<String> {
        let (pending_tunnel, reactor) = channel
            .new_tunnel(
                Arc::new(crate::circuit::SimpleTimeoutEstimator) as Arc<dyn TimeoutEstimator>
            )
            .await
            .map_err(|e| {
                TorError::Internal(format!("Failed to create pending tunnel for dir: {}", e))
            })?;
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_futures::spawn_local(async move {
            if let Err(e) = reactor.run().await {
                error!("Dir circuit reactor finished with error: {}", e);
            }
        });
        #[cfg(not(target_arch = "wasm32"))]
        tokio::spawn(async move {
            if let Err(e) = reactor.run().await {
                error!("Dir circuit reactor finished with error: {}", e);
            }
        });
        let params = crate::circuit::make_circ_params()?;
        let tunnel = Arc::new(
            pending_tunnel
                .create_firsthop_fast(params)
                .await
                .map_err(|e| TorError::Internal(format!("Failed to create dir circuit: {}", e)))?,
        );

        let mut combined = String::new();
        for path in paths {
            let mut stream = tunnel
                .clone()
                .begin_dir_stream()
                .await
                .map_err(|e| TorError::Internal(format!("Failed to begin dir stream: {}", e)))?;
            let request =
                format!("GET {path} HTTP/1.0\r\nHost: directory\r\nConnection: close\r\n\r\n");
            stream
                .write_all(request.as_bytes())
                .await
                .map_err(|e| TorError::Network(format!("Failed to write dir request: {}", e)))?;
            stream
                .flush()
                .await
                .map_err(|e| TorError::Network(format!("Failed to flush dir request: {}", e)))?;
            let mut response = Vec::new();
            stream
                .read_to_end(&mut response)
                .await
                .map_err(|e| TorError::Network(format!("Failed to read dir response: {}", e)))?;
            let start = response
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
                .map(|i| i + 4)
                .unwrap_or(0);
            combined.push_str(&dir_body(&response[start..], true)?);
        }
        Ok(combined)
    }
}

/// Mycel: body of a directory reply, inflated when requested compressed (`.z`, zlib).
fn dir_body(body: &[u8], compressed: bool) -> Result<String> {
    if !compressed {
        return Ok(String::from_utf8_lossy(body).to_string());
    }
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(body)
        .read_to_end(&mut out)
        .map_err(|e| TorError::ConsensusFetch(format!("Unreadable directory reply: {}", e)))?;
    Ok(String::from_utf8_lossy(&out).to_string())
}

/// Decompress brotli-compressed data
#[cfg(target_arch = "wasm32")]
fn decompress_brotli(compressed: &[u8]) -> std::io::Result<String> {
    let mut decompressed = Vec::new();
    let mut decoder = brotli::Decompressor::new(compressed, 4096);
    decoder.read_to_end(&mut decompressed)?;
    String::from_utf8(decompressed)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

/// Fetch a URL and return the response body as bytes (WASM only)
/// Relays usable for our circuits: every microdescriptor must match a digest listed in the
/// verified consensus (so it is authentic), and enough of the usable relays must be present.
fn relays_from_consensus(consensus: &MdConsensus, microdescs_body: &str) -> Result<Vec<Relay>> {
    let mut router_statuses = HashMap::new();
    for router in consensus.relays() {
        router_statuses.insert(*router.md_digest(), router.clone());
    }
    // Relays listed in a consensus are implicitly Running and Valid.
    let n_usable = consensus.relays().iter().filter(|r| r.is_flagged_fast()).count();

    let mut relays = Vec::new();
    let reader = MicrodescReader::new(microdescs_body, &AllowAnnotations::AnnotationsNotAllowed)?;
    for microdesc in reader {
        let microdesc = match microdesc {
            Ok(md) => md.into_microdesc(),
            Err(e) => {
                warn!("Failed to parse microdescriptor: {}", e);
                continue;
            }
        };
        let Some(router) = router_statuses.get(microdesc.digest()) else {
            continue;
        };
        let Some(addr) = router.addrs().next() else {
            continue;
        };

        let mut flags = std::collections::HashSet::new();
        for (on, name) in [
            (router.is_flagged_fast(), "Fast"),
            (router.is_flagged_stable(), "Stable"),
            (router.is_flagged_guard(), "Guard"),
            (router.is_flagged_exit(), "Exit"),
            (router.is_flagged_bad_exit(), "BadExit"),
            (router.is_flagged_hsdir(), "HSDir"),
            (router.is_flagged_v2dir(), "V2Dir"),
        ] {
            if on {
                flags.insert(name.to_string());
            }
        }

        let mut relay = Relay::new(
            hex::encode(router.rsa_identity().as_bytes()),
            router.nickname().to_string(),
            addr.ip().to_string(),
            addr.port(),
            flags,
            hex::encode(microdesc.ntor_key().as_bytes()),
        );
        relay.ed25519_identity = Some(hex::encode(microdesc.ed25519_id().as_bytes()));
        // Mycel: the bandwidth weight drives path selection (upstream never set it, so every
        // client used the same few relays).
        relay.consensus_weight = match router.weight() {
            RelayWeight::Measured(w) | RelayWeight::Unmeasured(w) => *w,
            _ => 0,
        };
        relay.family = microdesc
            .family()
            .members()
            .map(|id| hex::encode(id.as_bytes()))
            .collect();
        relay.exit_https = microdesc.ipv4_policy().allows_port(443);
        relays.push(relay);
    }

    let n_loaded = relays.iter().filter(|r| r.flags.contains("Fast")).count();
    if n_usable == 0 || (n_loaded as f64) < (n_usable as f64) * MIN_MICRODESC_COVERAGE {
        return Err(TorError::ConsensusFetch(format!(
            "Only {} of {} usable relays have a microdescriptor: refusing a partial directory",
            n_loaded, n_usable
        )));
    }
    Ok(relays)
}

#[cfg(target_arch = "wasm32")]
async fn fetch_url(url: &str) -> std::result::Result<Vec<u8>, String> {
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;
    use web_sys::{Request, RequestInit, Response};

    let window = web_sys::window().ok_or("No window")?;

    let mut opts = RequestInit::new();
    opts.set_method("GET");

    let request = Request::new_with_str_and_init(url, &opts)
        .map_err(|e| format!("Failed to create request: {:?}", e))?;

    let resp_value = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(|e| format!("Fetch failed: {:?}", e))?;

    let resp: Response = resp_value
        .dyn_into()
        .map_err(|_| "Response is not a Response")?;

    if !resp.ok() {
        return Err(format!("HTTP error: {}", resp.status()));
    }

    let array_buffer = JsFuture::from(
        resp.array_buffer()
            .map_err(|e| format!("Failed to get array buffer: {:?}", e))?,
    )
    .await
    .map_err(|e| format!("Failed to read response: {:?}", e))?;

    let uint8_array = js_sys::Uint8Array::new(&array_buffer);
    let mut bytes = vec![0u8; uint8_array.length() as usize];
    uint8_array.copy_to(&mut bytes);

    Ok(bytes)
}
