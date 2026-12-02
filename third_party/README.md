# Code tiers

## webtor-rs

Client Tor en WebAssembly : l'application web joint Mycel à travers le réseau Tor, sans rien
installer. L'adresse IP de l'utilisateur est cachée à Mycel comme à tout le monde.

- Origine : <https://github.com/ethereum/webtor-rs>, commit `46ce820` (2 décembre 2026), licence
  MIT (`Cargo.toml`). Fondé sur Arti 1.8.0, l'implémentation de Tor en Rust du Tor Project
  (MIT ou Apache-2.0), avec les adaptations WebAssembly de webtor-rs.
- Copié sans le dépôt git, sans les fichiers d'agents (`.agents`, `.devin`) et, dans
  `vendor/arti/crates`, seulement les crates utilisées (35 sur 64).
- Toutes les modifications de Mycel sont dans des commits séparés, après la copie d'origine :
  `git log -- third_party/webtor-rs`.

Construction (compilateur nightly fixé par `rust-toolchain.toml`) :

```sh
cd third_party/webtor-rs
cargo build --release -p webtor-wasm --target wasm32-unknown-unknown
wasm-bindgen --target web --out-dir ../../apps/web/src/tor \
  target/wasm32-unknown-unknown/release/webtor_wasm.wasm
```
