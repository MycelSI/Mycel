//! Cœur de Mycel : la logique partagée par la CLI, les services et les apps.

pub mod chutes;
pub use mycel_credits as credits;
#[cfg(feature = "wallet")]
pub mod wallet;

/// Version du cœur, tirée de `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Renvoie la version du cœur.
pub fn version() -> &'static str {
    VERSION
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_matches_manifest() {
        assert_eq!(version(), env!("CARGO_PKG_VERSION"));
        assert!(!version().is_empty());
    }
}
