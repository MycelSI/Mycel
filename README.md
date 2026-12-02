# Mycel

Monorepo de Mycel.

```
crates/
  mycel-core/   cœur en Rust (bibliothèque)
  mycel-cli/    outil en ligne de commande (binaire `mycel`)
  mycel-credits/ crédits anonymes (signatures aveugles, RFC 9474)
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

## Crédits anonymes

Le compte qui paie n'est pas celui qui discute : on retire son solde en jetons signés à
l'aveugle, puis on les dépose sur un compte neuf (voir `services/README.md`).

```sh
cargo run -p mycel-cli -- credits withdraw 10   # 10 $ du compte MYCEL_TOKEN → jetons
cargo run -p mycel-cli -- credits redeem        # jetons → compte neuf (nouveau MYCEL_TOKEN)
```

Empreinte des clés de la passerelle Mycel (la même pour tout le monde). Le client refuse
d'autres clés si `MYCEL_CREDIT_KEYS_FINGERPRINT` est défini :

```
MYCEL_CREDIT_KEYS_FINGERPRINT=8f2b1eb3c205c6f566c0ef136fd7e3fcd04bb9c885dd438b34f51e9c62b5632d
```

## Anonymat réseau (Tor)

Mycel ne garde aucune adresse IP, mais son serveur voit celle de qui se connecte. Pour la cacher
à tout le monde, Mycel compris, on passe par son adresse .onion (application et API à la même
adresse, voir `deploy/tor/`). Il n'y a pas de nœud de sortie : personne ne voit à la fois l'IP
et Mycel.

- **Application** : ouvrir l'adresse .onion dans Tor Browser.
- **CLI et bibliothèque `mycel-core`** (clé d'API `myc_…` dans `MYCEL_TOKEN`) : avec Tor lancé
  (port SOCKS 9050), tout passe par Tor, vérifications d'enclave comprises (Intel, NVIDIA,
  Chutes) :
  ```sh
  ALL_PROXY=socks5h://127.0.0.1:9050 MYCEL_GATEWAY_URL=http://zdjlskqf2jnzysmgl7up5epwsuomd7tfmneabri73zfx6mrlbudy2bad.onion \
    mycel chat Qwen/Qwen3.6-27B-TEE "Bonjour"
  ```
  `socks5h` (avec le h) fait résoudre les noms par Tor : obligatoire pour une adresse .onion.

La passerelle n'a pas de point d'entrée OpenAI en clair : elle ne voit jamais le texte. Le
chiffrement se fait chez le client (CLI, `mycel-core`, application).

## Licence

Mycel est un logiciel libre sous licence [GNU AGPL-3.0](LICENSE) (ou toute version ultérieure). Si vous faites tourner une version modifiée comme service, vous devez publier vos modifications.
