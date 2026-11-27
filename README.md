# Mycel

Monorepo de Mycel.

```
crates/
  mycel-core/   cœur en Rust (bibliothèque)
  mycel-cli/    outil en ligne de commande (binaire `mycel`)
services/
  mycel-gateway/ passerelle : relaie le chiffré vers Chutes, n'enregistre rien
apps/           applications
.github/        CI GitHub Actions
```

## Développement

Prérequis : Rust via [rustup](https://rustup.rs). La toolchain est fixée par
`rust-toolchain.toml`.

```sh
cargo build                 # compiler tout le workspace
cargo test                  # lancer les tests
cargo run -p mycel-cli -- version
docker compose up --build   # passerelle locale sur 127.0.0.1:8080
cargo run -p mycel-cli -- models
cargo run -p mycel-cli -- attest Qwen/Qwen3.6-27B-TEE
cargo run -p mycel-cli -- chat Qwen/Qwen3.6-27B-TEE "Bonjour"
cargo fmt --all             # formater
cargo clippy --workspace --all-targets
```

La CI (`.github/workflows/ci.yml`) vérifie le formatage, clippy, les tests et
le build à chaque push et à chaque pull request.

## Licence

Mycel est un logiciel libre sous licence [GNU AGPL-3.0](LICENSE) (ou toute version ultérieure). Si vous faites tourner une version modifiée comme service, vous devez publier vos modifications.
