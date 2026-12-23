<p align="center">
  <img src="apps/landing/public/og.png" alt="Mycel — The AI no one can read" width="100%">
</p>

<p align="center">
  <b>Encrypted on your device · Computed in GPU enclaves · Relayed by the community</b>
</p>

<p align="center">
  <a href="https://app.mycels.xyz">App</a> ·
  <a href="https://mycels.xyz">Website</a> ·
  <a href="https://mycels.xyz/learn">How it works</a> ·
  <a href="https://mycels.xyz/nodes">Run a node</a> ·
  <a href="https://x.com/Mycelsi">@Mycelsi</a>
</p>

<p align="center">
  <a href="LICENSE"><img alt="License: AGPL-3.0" src="https://img.shields.io/badge/license-AGPL--3.0-5ef2b3?style=flat-square"></a>
  <a href="https://github.com/MycelSI/Mycel/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/MycelSI/Mycel/ci.yml?branch=main&style=flat-square&label=CI"></a>
  <img alt="Rust" src="https://img.shields.io/badge/core-Rust-0b1118?style=flat-square&logo=rust">
  <img alt="Tor" src="https://img.shields.io/badge/network-Tor%20built%20in-0b1118?style=flat-square&logo=torproject">
  <img alt="Bittensor" src="https://img.shields.io/badge/compute-Bittensor-0b1118?style=flat-square">
</p>

---

**Mycel is an AI chat and API that no one can read — not even Mycel.**
Every message is encrypted on your device for **one single machine** that has just proven, with Intel TDX
and NVIDIA confidential-computing hardware, that it runs the official software inside an enclave. Models
run on decentralized GPU infrastructure ([Chutes](https://chutes.ai), on Bittensor). The app reaches
Mycel through **Tor, built into the page**, so Mycel does not learn who is talking either.

No email, no password: your account is a recovery phrase or a wallet signature. You pay with crypto, and
the account that pays is not the one that talks.

## How a message travels

```mermaid
flowchart LR
    A["Your device<br/><sub>encrypts for one verified enclave</sub>"] -- "Tor (in the page)" --> N["Mycel node<br/><sub>community entry point</sub>"]
    N --> T["3 Tor relays"]
    T --> G["Mycel gateway<br/><sub>relays sealed bytes, bills usage</sub>"]
    G --> E["GPU enclave<br/><sub>Intel TDX + NVIDIA CC<br/>the only place it is decrypted</sub>"]
```

1. **Verify first.** Before sending anything, your device checks the machine's TDX quote (Intel
   collateral), that debug mode is off, the GPU attestation (NVIDIA), and that its measurements match an
   official image published by Chutes. The proof is bound to a fresh, public [drand](https://drand.love)
   round. **If any check fails, nothing is sent.**
2. **Encrypt for that machine only.** ML-KEM-768 (post-quantum) + ChaCha20-Poly1305, keyed to the
   enclave that was just verified. The answer streams back encrypted the same way.
3. **Hide where it comes from.** Tor runs inside the web app ([webtor-rs](third_party/webtor-rs), Arti in
   WebAssembly): the gateway sees requests, never your IP address. The whole app is also served at an
   `.onion` address.
4. **Pay without linking.** Deposits land on a funding account; balance moves to your chat account as
   blind-signed anonymous credits ([RFC 9474](https://www.rfc-editor.org/rfc/rfc9474)), so Mycel cannot
   link who pays to who talks.

### What Mycel can and cannot see

| | Mycel |
|---|---|
| Your messages and the AI's answers | **Never** — they are decrypted only inside the verified enclave |
| Your IP address while chatting | **No** — requests arrive through Tor |
| Which account paid for which chat | **No** — anonymous credits break the link |
| Your email, name, phone | **Never asked** |
| That someone loaded the website | Yes, like any website |
| How many tokens an account used | Yes, to bill it — counted from encrypted sizes, no content |

The honest version, limits included, is in [docs/privacy.md](docs/privacy.md) and on
[mycels.xyz/learn](https://mycels.xyz/learn).

## Mycel nodes

Anyone can turn a computer into a **door into Tor** for Mycel users. A node relays encrypted bytes only:
it never sees a message, never runs the AI, and connects only to Tor guard relays from the signed network
map. It works behind any router — directly when it can be reached, otherwise in **WebRTC mode** (Mycel
introduces each user to the node, then they connect directly).

- One program for Windows and Linux (macOS and Raspberry Pi builds come from CI), with a control panel in the browser, autostart, and
  automatic router setup (UPnP) and HTTPS certificate.
- Registration with a wallet signature — no transaction, no fee.
- 25% of Mycel's margin goes to a miners pool, shared every Monday by uptime (one share per IP address)
  and published with a Merkle root. Rewards are paid in the Mycel token (MYCEL on Robinhood Chain, `0x849f7c6c02418c92e28f02b068ddd4989c4e53b9`).

Download and follow your nodes in the **Mining** tab of the [app](https://app.mycels.xyz/mining). Details:
[docs/mining.md](docs/mining.md) (install, checks, scoring) and [docs/economics.md](docs/economics.md)
(where the money goes, buybacks, token fees).

## Repository

```
crates/
  mycel-core/      Rust core: attestation (TDX, GPU, official image, drand freshness), post-quantum
                   E2EE, gateway client. Also compiles to WebAssembly.
  mycel-web/       wasm-bindgen layer of the core for the browser (accounts, chat, credits)
  mycel-credits/   anonymous credits: RSA blind signatures (RFC 9474)
  mycel-cli/       command-line tool `mycel`
  mycel-node/      the Mycel node: relay, browser control panel, UPnP, ACME, WebRTC mode
services/
  mycel-gateway/   gateway (axum): relays to Chutes, billing, deposits, treasury, nodes, rewards
apps/
  web/             the app (React 19, Vite, Tailwind 4), runs the core and Tor in WebAssembly
  landing/         the website
docs/              documentation: privacy, mining, economics and the token
contracts/         Solidity (Foundry): unique deposit addresses, optional auto-refill
deploy/            Docker Compose, Caddy, Tor onion service, node installer
third_party/       webtor-rs (Tor in the browser), vendored and modified — see MYCEL-CHANGES.md
```

## Build and run

Requirements: Rust via [rustup](https://rustup.rs) (the toolchain is pinned in `rust-toolchain.toml`),
Node.js 22+ for the web apps, Docker for the gateway image.

```sh
cargo build                              # the whole workspace
cargo test --workspace                   # tests
cargo clippy --workspace --all-targets   # lints
```

**Command line** — talk to an enclave from your terminal:

```sh
cargo run -p mycel-cli -- models
cargo run -p mycel-cli -- attest moonshotai/Kimi-K2.6-TEE     # verify an enclave, print the report
MYCEL_TOKEN=myc_… cargo run -p mycel-cli -- chat moonshotai/Kimi-K2.6-TEE "Hello"
```

Through Tor, with the onion address (Tor running on port 9050):

```sh
ALL_PROXY=socks5h://127.0.0.1:9050 \
MYCEL_GATEWAY_URL=http://zdjlskqf2jnzysmgl7up5epwsuomd7tfmneabri73zfx6mrlbudy2bad.onion \
  mycel chat moonshotai/Kimi-K2.6-TEE "Hello"
```

**Web app** — `cd apps/web && npm install && npm run wasm && npm run dev`.

**Gateway** — `cd deploy && cp .env.example .env` (fill it in), then `docker compose up --build`.
Production setup: [`deploy/README.md`](deploy/README.md).

## Verify, don't trust

- **The enclave**: the app and the CLI verify every machine themselves before encrypting; the gateway
  cannot fake a proof (Intel and NVIDIA signatures, Chutes' published measurements fetched directly from
  Chutes).
- **Anonymous credits**: Mycel's credit keys have one fingerprint for everyone. Clients refuse any other
  keys, which could be used to mark tokens:
  ```
  8f2b1eb3c205c6f566c0ef136fd7e3fcd04bb9c885dd438b34f51e9c62b5632d
  ```
- **The Tor network map** served by Mycel is checked in the browser against the directory authorities'
  signatures.
- **Node rewards** are published every week with a Merkle root anyone can recompute:
  `https://api.mycels.xyz/mycel/nodes/rewards`.

Found a security issue? Please report it privately to **mycellrgh@proton.me** rather than opening a
public issue.

## License

Mycel is free software under the [GNU AGPL-3.0](LICENSE) or any later version: if you run a modified
version as a service, you must publish your changes.

Third-party code keeps its own license: [webtor-rs](third_party/webtor-rs) (MIT) and the Arti crates it
vendors (MIT or Apache-2.0).
