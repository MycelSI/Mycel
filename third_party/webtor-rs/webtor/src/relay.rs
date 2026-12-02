//! Tor relay management and selection

use crate::error::{Result, TorError};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::str::FromStr;
use tor_linkspec::OwnedCircTarget;
use tor_llcrypto::pk::{
    curve25519::PublicKey as Curve25519PublicKey, ed25519::Ed25519Identity, rsa::RsaIdentity,
};
use tor_protover::Protocols;
use tracing::{debug, info};

/// Tor relay information
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Relay {
    pub fingerprint: String,
    pub nickname: String,
    pub address: String,
    pub or_port: u16,
    pub dir_port: Option<u16>,
    pub flags: HashSet<String>,
    pub bandwidth: u64,
    pub consensus_weight: u32,
    pub version: String,
    pub microdescriptor_hash: String,

    // New fields for keys
    #[serde(default)]
    pub ed25519_identity: Option<String>, // Hex encoded
    #[serde(default)]
    pub ntor_onion_key: Option<String>, // Hex encoded

    /// Mycel: fingerprints (lowercase hex) this relay declares as its family.
    #[serde(default)]
    pub family: Vec<String>,
    /// Mycel: the relay's exit policy accepts port 443.
    #[serde(default)]
    pub exit_https: bool,
}

impl Relay {
    /// Create a new Relay instance
    pub fn new(
        fingerprint: String,
        nickname: String,
        address: String,
        or_port: u16,
        flags: HashSet<String>,
        ntor_onion_key: String,
    ) -> Self {
        Self {
            fingerprint,
            nickname,
            address,
            or_port,
            dir_port: None,
            flags,
            bandwidth: 0,
            consensus_weight: 0,
            version: String::new(),
            microdescriptor_hash: String::new(),
            ed25519_identity: None,
            ntor_onion_key: Some(ntor_onion_key),
            family: Vec::new(),
            exit_https: false,
        }
    }

    /// The /16 network of this relay (IPv4), or its /32 prefix (IPv6): Tor never puts two
    /// relays of the same network in one circuit.
    pub fn network(&self) -> String {
        match std::net::IpAddr::from_str(&self.address) {
            Ok(std::net::IpAddr::V4(ip)) => {
                let o = ip.octets();
                format!("{}.{}", o[0], o[1])
            }
            Ok(std::net::IpAddr::V6(ip)) => {
                let s = ip.segments();
                format!("{:x}:{:x}", s[0], s[1])
            }
            Err(_) => self.address.clone(),
        }
    }

    /// Both relays declare each other as family (Tor's rule).
    pub fn same_family(&self, other: &Relay) -> bool {
        let lists = |a: &Relay, b: &Relay| a.family.iter().any(|f| f.eq_ignore_ascii_case(&b.fingerprint));
        lists(self, other) && lists(other, self)
    }

    /// Convert to OwnedCircTarget for circuit creation
    pub fn as_circ_target(&self) -> Result<OwnedCircTarget> {
        let mut builder = OwnedCircTarget::builder();

        {
            let chan_builder = builder.chan_target();

            // Add addresses
            if let Ok(ip) = std::net::IpAddr::from_str(&self.address) {
                chan_builder.addrs(vec![std::net::SocketAddr::new(ip, self.or_port)]);
            } else {
                return Err(TorError::Configuration(format!(
                    "Invalid relay address: {}",
                    self.address
                )));
            }

            // RSA Identity
            if let Ok(bytes) = hex::decode(&self.fingerprint) {
                if bytes.len() == 20 {
                    if let Some(rsa_id) = RsaIdentity::from_bytes(&bytes) {
                        chan_builder.rsa_identity(rsa_id);
                    } else {
                        return Err(TorError::Configuration("Invalid RSA identity".to_string()));
                    }
                } else {
                    return Err(TorError::Configuration(
                        "Invalid RSA identity length".to_string(),
                    ));
                }
            } else {
                return Err(TorError::Configuration(
                    "Invalid RSA identity hex".to_string(),
                ));
            }

            // Ed25519 Identity
            if let Some(ref ed_hex) = self.ed25519_identity {
                let bytes = hex::decode(ed_hex).map_err(|_| {
                    TorError::Configuration("Invalid Ed25519 identity hex".to_string())
                })?;
                let ed_id = Ed25519Identity::from_bytes(&bytes).ok_or_else(|| {
                    TorError::Configuration("Invalid Ed25519 identity".to_string())
                })?;
                chan_builder.ed_identity(ed_id);
            }
        }

        // ntor key
        let ntor_hex = self
            .ntor_onion_key
            .as_deref()
            .ok_or_else(|| TorError::Configuration("Missing ntor onion key".to_string()))?;
        if let Ok(bytes) = hex::decode(ntor_hex) {
            if bytes.len() == 32 {
                let mut key_bytes = [0u8; 32];
                key_bytes.copy_from_slice(&bytes);
                builder.ntor_onion_key(Curve25519PublicKey::from(key_bytes));
            } else {
                return Err(TorError::Configuration(
                    "Invalid ntor key length".to_string(),
                ));
            }
        } else {
            return Err(TorError::Configuration("Invalid ntor key hex".to_string()));
        }

        // Protocols
        builder.protocols(Protocols::default());

        builder
            .build()
            .map_err(|e| TorError::Internal(format!("Failed to build circ target: {}", e)))
    }
}

/// Relay selection criteria
#[derive(Debug, Clone)]
pub struct RelayCriteria {
    pub need_flags: HashSet<String>,
    pub exclude_flags: HashSet<String>,
    pub exclude_fingerprints: HashSet<String>,
    pub min_bandwidth: u64,
    pub max_selection: usize,
    /// Mycel: the exit policy must accept port 443.
    pub need_exit_https: bool,
    /// Mycel: relays already in the path (no same /16 network, no same family).
    pub away_from: Vec<Relay>,
}

impl Default for RelayCriteria {
    fn default() -> Self {
        Self {
            need_flags: HashSet::new(),
            exclude_flags: HashSet::new(),
            exclude_fingerprints: HashSet::new(),
            min_bandwidth: 0,
            max_selection: 10,
            need_exit_https: false,
            away_from: Vec::new(),
        }
    }
}

impl RelayCriteria {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_flag(mut self, flag: &str) -> Self {
        self.need_flags.insert(flag.to_string());
        self
    }

    pub fn without_flag(mut self, flag: &str) -> Self {
        self.exclude_flags.insert(flag.to_string());
        self
    }

    pub fn without_fingerprint(mut self, fingerprint: &str) -> Self {
        self.exclude_fingerprints.insert(fingerprint.to_string());
        self
    }

    pub fn without_fingerprints(mut self, fingerprints: Vec<String>) -> Self {
        for fp in fingerprints {
            self.exclude_fingerprints.insert(fp);
        }
        self
    }

    pub fn with_min_bandwidth(mut self, bandwidth: u64) -> Self {
        self.min_bandwidth = bandwidth;
        self
    }

    pub fn with_max_selection(mut self, max: usize) -> Self {
        self.max_selection = max;
        self
    }

    /// Exit policy must accept HTTPS (port 443).
    pub fn with_exit_https(mut self) -> Self {
        self.need_exit_https = true;
        self
    }

    /// Not this relay, nor one of its network or family.
    pub fn away_from(mut self, relay: &Relay) -> Self {
        self.exclude_fingerprints.insert(relay.fingerprint.clone());
        self.away_from.push(relay.clone());
        self
    }

    fn accepts(&self, relay: &Relay) -> bool {
        !self.exclude_fingerprints.contains(&relay.fingerprint)
            && self.need_flags.iter().all(|f| relay.flags.contains(f))
            && !self.exclude_flags.iter().any(|f| relay.flags.contains(f))
            && relay.bandwidth >= self.min_bandwidth
            && (!self.need_exit_https || relay.exit_https)
            && self
                .away_from
                .iter()
                .all(|r| r.network() != relay.network() && !r.same_family(relay))
    }
}

/// Relay manager for selecting appropriate relays
pub struct RelayManager {
    pub relays: Vec<Relay>,
}

impl RelayManager {
    pub fn new(relays: Vec<Relay>) -> Self {
        Self { relays }
    }

    /// Select relays matching the given criteria
    pub fn select_relays(&self, criteria: &RelayCriteria) -> Result<Vec<Relay>> {
        let mut candidates: Vec<&Relay> = self
            .relays
            .iter()
            .filter(|relay| criteria.accepts(relay))
            .collect();

        if candidates.is_empty() {
            return Err(TorError::relay_selection(
                "No relays match the selection criteria",
            ));
        }

        // Sort by consensus weight (higher is better)
        candidates.sort_by_key(|relay| std::cmp::Reverse(relay.consensus_weight));

        // Take top candidates
        let selected: Vec<Relay> = candidates
            .into_iter()
            .take(criteria.max_selection)
            .cloned()
            .collect();

        info!(
            "Selected {} relays from {} total",
            selected.len(),
            self.relays.len()
        );
        debug!("Selection criteria: {:?}", criteria);

        Ok(selected)
    }

    /// Select a single relay at random, weighted by its consensus bandwidth weight, among all
    /// the relays that match (Mycel: upstream chose uniformly among the first ten by weight,
    /// which, with weights never filled, meant the same few relays for every client).
    pub fn select_relay(&self, criteria: &RelayCriteria) -> Result<Relay> {
        use rand::Rng;

        let candidates: Vec<&Relay> = self
            .relays
            .iter()
            .filter(|relay| criteria.accepts(relay))
            .collect();
        if candidates.is_empty() {
            return Err(TorError::relay_selection("No suitable relays found"));
        }
        let total: u64 = candidates.iter().map(|r| u64::from(r.consensus_weight)).sum();
        let mut rng = rand::thread_rng();
        if total == 0 {
            return Ok(candidates[rng.gen_range(0..candidates.len())].clone());
        }
        let mut pick = rng.gen_range(0..total);
        for relay in &candidates {
            let w = u64::from(relay.consensus_weight);
            if pick < w {
                return Ok((*relay).clone());
            }
            pick -= w;
        }
        Ok(candidates[candidates.len() - 1].clone())
    }

    /// Get relay by fingerprint
    pub fn get_relay(&self, fingerprint: &str) -> Option<&Relay> {
        self.relays
            .iter()
            .find(|relay| relay.fingerprint == fingerprint)
    }

    /// Update relay list from consensus
    pub fn update_relays(&mut self, new_relays: Vec<Relay>) {
        info!(
            "Updating relay list: {} -> {} relays",
            self.relays.len(),
            new_relays.len()
        );
        self.relays = new_relays;
    }
}

/// Common relay flag constants
pub mod flags {
    pub const AUTHORITY: &str = "Authority";
    pub const BAD_EXIT: &str = "BadExit";
    pub const EXIT: &str = "Exit";
    pub const FAST: &str = "Fast";
    pub const GUARD: &str = "Guard";
    pub const HSDIR: &str = "HSDir";
    pub const NAMED: &str = "Named";
    pub const STABLE: &str = "Stable";
    pub const RUNNING: &str = "Running";
    pub const VALID: &str = "Valid";
    pub const V2DIR: &str = "V2Dir";
}

/// Helper functions for common relay selections
pub mod selection {
    use super::*;

    /// Select middle relays (Fast, Stable, V2Dir)
    pub fn middle_relays() -> RelayCriteria {
        RelayCriteria::new()
            .with_flag(flags::FAST)
            .with_flag(flags::STABLE)
            .with_flag(flags::V2DIR)
    }

    /// Select exit relays (Fast, Stable, Exit, not BadExit, accepting port 443)
    pub fn exit_relays() -> RelayCriteria {
        RelayCriteria::new()
            .with_flag(flags::FAST)
            .with_flag(flags::STABLE)
            .with_flag(flags::EXIT)
            .without_flag(flags::BAD_EXIT)
            .with_exit_https()
    }

    /// Select guard relays (Fast, Stable, Guard)
    pub fn guard_relays() -> RelayCriteria {
        RelayCriteria::new()
            .with_flag(flags::FAST)
            .with_flag(flags::STABLE)
            .with_flag(flags::GUARD)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_test_relay(fingerprint: &str, flags: Vec<&str>) -> Relay {
        Relay::new(
            fingerprint.to_string(),
            format!("test_{}", fingerprint),
            "127.0.0.1".to_string(),
            9001,
            flags.into_iter().map(String::from).collect(),
            "0000000000000000000000000000000000000000000000000000000000000000".to_string(),
        )
    }

    fn https_exit(mut r: Relay) -> Relay {
        r.exit_https = true;
        r
    }

    fn at(mut r: Relay, address: &str, weight: u32) -> Relay {
        r.address = address.to_string();
        r.consensus_weight = weight;
        r
    }

    #[test]
    fn test_relay_selection() {
        let relays = vec![
            create_test_relay("relay1", vec![flags::FAST, flags::STABLE, flags::V2DIR]),
            https_exit(create_test_relay("relay2", vec![flags::FAST, flags::STABLE, flags::EXIT])),
            https_exit(create_test_relay(
                "relay3",
                vec![flags::FAST, flags::STABLE, flags::EXIT, flags::BAD_EXIT],
            )),
        ];

        let manager = RelayManager::new(relays);

        // Test middle relay selection
        let middle_criteria = selection::middle_relays();
        let middle_relays = manager.select_relays(&middle_criteria).unwrap();
        assert_eq!(middle_relays.len(), 1);
        assert!(middle_relays[0].flags.contains(flags::V2DIR));

        // Test exit relay selection
        let exit_criteria = selection::exit_relays();
        let exit_relays = manager.select_relays(&exit_criteria).unwrap();
        assert_eq!(exit_relays.len(), 1);
        assert!(exit_relays[0].flags.contains(flags::EXIT));
        assert!(!exit_relays[0].flags.contains(flags::BAD_EXIT));
    }

    /// Mycel: an exit whose policy refuses port 443 is never chosen.
    #[test]
    fn exit_must_accept_https() {
        let manager = RelayManager::new(vec![create_test_relay(
            "a",
            vec![flags::FAST, flags::STABLE, flags::EXIT],
        )]);
        assert!(manager.select_relay(&selection::exit_relays()).is_err());
    }

    /// Mycel: the choice follows the bandwidth weights (upstream always took the same relays).
    #[test]
    fn selection_is_weighted_by_bandwidth() {
        let manager = RelayManager::new(vec![
            at(create_test_relay("big", vec![flags::FAST]), "10.0.0.1", 9_000),
            at(create_test_relay("small", vec![flags::FAST]), "10.1.0.1", 1_000),
        ]);
        let criteria = RelayCriteria::new().with_flag(flags::FAST);
        let big = (0..2_000)
            .filter(|_| manager.select_relay(&criteria).unwrap().fingerprint == "big")
            .count();
        // Expected 1800 of 2000; far outside this range means the weights are ignored.
        assert!((1_650..=1_950).contains(&big), "big chosen {big} times");
    }

    /// Mycel: no two relays of one /16 network or one family in a circuit.
    #[test]
    fn path_avoids_same_network_and_family() {
        let middle = at(create_test_relay("m", vec![flags::FAST]), "192.168.1.1", 100);
        let same_net = at(create_test_relay("n", vec![flags::FAST]), "192.168.200.7", 100);
        let mut fam_a = at(create_test_relay("fa", vec![flags::FAST]), "10.0.0.1", 100);
        let mut fam_b = at(create_test_relay("fb", vec![flags::FAST]), "10.9.0.1", 100);
        fam_a.family = vec!["fb".into()];
        fam_b.family = vec!["fa".into()];
        let other = at(create_test_relay("o", vec![flags::FAST]), "172.16.0.1", 100);

        let manager = RelayManager::new(vec![same_net.clone(), other.clone()]);
        let criteria = RelayCriteria::new().with_flag(flags::FAST).away_from(&middle);
        for _ in 0..50 {
            assert_eq!(manager.select_relay(&criteria).unwrap().fingerprint, "o");
        }

        let manager = RelayManager::new(vec![fam_b, other]);
        let criteria = RelayCriteria::new().with_flag(flags::FAST).away_from(&fam_a);
        for _ in 0..50 {
            assert_eq!(manager.select_relay(&criteria).unwrap().fingerprint, "o");
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    mod proptests {
        use super::*;
        use proptest::prelude::*;

        const ALL_FLAGS: &[&str] = &[
            flags::AUTHORITY,
            flags::BAD_EXIT,
            flags::EXIT,
            flags::FAST,
            flags::GUARD,
            flags::HSDIR,
            flags::NAMED,
            flags::STABLE,
            flags::RUNNING,
            flags::VALID,
            flags::V2DIR,
        ];

        fn relay_flags_strategy() -> impl Strategy<Value = HashSet<String>> {
            proptest::collection::hash_set(
                proptest::sample::select(ALL_FLAGS).prop_map(|s| s.to_string()),
                0..=ALL_FLAGS.len(),
            )
        }

        fn relay_strategy() -> impl Strategy<Value = Relay> {
            (
                "[a-f0-9]{8}", // fingerprint
                relay_flags_strategy(),
                0u64..1_000_000u64, // bandwidth
                0u32..100_000u32,   // consensus_weight
            )
                .prop_map(|(fingerprint, flags, bandwidth, weight)| {
                    let mut relay = Relay::new(
                        fingerprint.clone(),
                        format!("relay_{}", &fingerprint[..4]),
                        "127.0.0.1".to_string(),
                        9001,
                        flags,
                        "00".repeat(32),
                    );
                    relay.bandwidth = bandwidth;
                    relay.consensus_weight = weight;
                    relay
                })
        }

        fn criteria_strategy() -> impl Strategy<Value = RelayCriteria> {
            (
                relay_flags_strategy(),                               // need_flags
                relay_flags_strategy(),                               // exclude_flags
                proptest::collection::hash_set("[a-f0-9]{8}", 0..=3), // exclude_fingerprints
                0u64..500_000u64,                                     // min_bandwidth
                1usize..=10usize,                                     // max_selection
            )
                .prop_map(
                    |(
                        need_flags,
                        exclude_flags,
                        exclude_fingerprints,
                        min_bandwidth,
                        max_selection,
                    )| {
                        RelayCriteria {
                            need_flags,
                            exclude_flags,
                            exclude_fingerprints,
                            min_bandwidth,
                            max_selection,
                            need_exit_https: false,
                            away_from: Vec::new(),
                        }
                    },
                )
        }

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(128))]

            #[test]
            fn relay_selection_respects_invariants(
                relays in proptest::collection::vec(relay_strategy(), 0..=16),
                criteria in criteria_strategy(),
            ) {
                let mgr = RelayManager::new(relays.clone());
                let result = mgr.select_relays(&criteria);

                match result {
                    Ok(selected) => {
                        // Size bound
                        prop_assert!(selected.len() <= criteria.max_selection);

                        for r in &selected {
                            // Required flags present
                            for f in &criteria.need_flags {
                                prop_assert!(r.flags.contains(f),
                                    "Relay {} missing required flag {}", r.fingerprint, f);
                            }
                            // Excluded flags absent
                            for f in &criteria.exclude_flags {
                                prop_assert!(!r.flags.contains(f),
                                    "Relay {} has excluded flag {}", r.fingerprint, f);
                            }
                            // Excluded fingerprints not selected
                            prop_assert!(!criteria.exclude_fingerprints.contains(&r.fingerprint),
                                "Relay {} should have been excluded by fingerprint", r.fingerprint);
                            // Bandwidth threshold
                            prop_assert!(r.bandwidth >= criteria.min_bandwidth,
                                "Relay {} bandwidth {} below minimum {}",
                                r.fingerprint, r.bandwidth, criteria.min_bandwidth);
                        }

                        // Ordering: sorted by consensus_weight descending
                        for win in selected.windows(2) {
                            prop_assert!(win[0].consensus_weight >= win[1].consensus_weight,
                                "Relays not sorted by consensus_weight");
                        }
                    }
                    Err(_) => {
                        // When error, there must be no valid candidates
                        let manual_count = relays.iter().filter(|relay| {
                            !criteria.exclude_fingerprints.contains(&relay.fingerprint)
                                && criteria.need_flags.iter().all(|f| relay.flags.contains(f))
                                && criteria.exclude_flags.iter().all(|f| !relay.flags.contains(f))
                                && relay.bandwidth >= criteria.min_bandwidth
                        }).count();

                        prop_assert_eq!(manual_count, 0,
                            "select_relays returned error but {} candidates exist", manual_count);
                    }
                }
            }

            #[test]
            fn select_relay_picks_from_select_relays(
                relays in proptest::collection::vec(relay_strategy(), 1..=16),
                criteria in criteria_strategy(),
            ) {
                let mgr = RelayManager::new(relays);

                // Mycel: select_relay draws from every matching relay (weighted), not only the
                // first `max_selection`.
                let all = criteria.clone().with_max_selection(usize::MAX);
                let list_result = mgr.select_relays(&all);
                let single_result = mgr.select_relay(&criteria);

                match (list_result, single_result) {
                    (Ok(list), Ok(single)) => {
                        prop_assert!(list.iter().any(|r| r.fingerprint == single.fingerprint),
                            "select_relay returned {} not in select_relays list",
                            single.fingerprint);
                    }
                    (Err(_), Err(_)) => {
                        // Both error: consistent
                    }
                    (Ok(list), Err(_)) => {
                        prop_assert!(list.is_empty(),
                            "select_relay errored but select_relays returned {} items",
                            list.len());
                    }
                    (Err(_), Ok(single)) => {
                        prop_assert!(false,
                            "select_relays errored but select_relay returned {}",
                            single.fingerprint);
                    }
                }
            }
        }
    }
}
