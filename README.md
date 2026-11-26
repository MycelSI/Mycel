# Mycel

Monorepo de Mycel.

```
crates/
  mycel-core/   cœur en Rust (bibliothèque)
  mycel-cli/    outil en ligne de commande (binaire `mycel`)
services/       services backend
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
cargo fmt --all             # formater
cargo clippy --workspace --all-targets
```

La CI (`.github/workflows/ci.yml`) vérifie le formatage, clippy, les tests et
le build à chaque push et à chaque pull request.
