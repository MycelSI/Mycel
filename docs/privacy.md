# Privacy and security

Mycel's promise is simple: **your conversations are readable only by you and by the machine that
answers, and that machine proves it cannot keep them.** This page explains how, and where the limits
are.

## The four protections

### 1. Verify the machine before sending anything

Models run on GPU servers from [Chutes](https://chutes.ai) (on Bittensor) that use **confidential
computing**: Intel TDX for the processor and NVIDIA confidential computing for the GPU. Before a message
leaves your device, the app or the CLI checks:

- the machine's **TDX quote**, signed by Intel, with debug mode off;
- the **GPU attestation**, signed by NVIDIA;
- that the measured software matches an **official image published by Chutes**;
- that the proof is fresh: it is bound to a public [drand](https://drand.love) randomness round, so an
  old proof cannot be replayed.

If any check fails, **nothing is sent**. The gateway cannot fake these proofs: they are signed by Intel
and NVIDIA, and the reference measurements are fetched from Chutes directly.

### 2. Encrypt for that machine only

Each message is encrypted with **ML-KEM-768** (post-quantum key exchange) and **ChaCha20-Poly1305**, for
the key of the enclave that was just verified. The answer streams back encrypted the same way. Mycel's
gateway, the nodes and the network only ever carry sealed bytes.

### 3. Hide who is talking

Tor runs **inside the web page** ([webtor-rs](../third_party/webtor-rs), Arti compiled to WebAssembly).
The gateway sees requests arrive from the Tor network, never from your IP address. The first hop into
Tor is a **Mycel node** run by the community (see [mining](mining.md)). The Tor network map that Mycel
serves is checked in your browser against the signatures of the Tor directory authorities.

The whole app is also served at an `.onion` address, and the CLI works through any SOCKS proxy.

### 4. Pay without linking

There is no email, no password and no identity. An account is a recovery phrase or a wallet signature.

You deposit crypto on a **funding account**. Your balance then moves to your **chat account** as
**anonymous credits**: RSA blind signatures ([RFC 9474](https://www.rfc-editor.org/rfc/rfc9474)). Your
device creates tokens, blinds them, and has Mycel sign them without seeing them. Mycel can check that
a credit is valid and unspent, but cannot tell which payment it came from.

Every user must get the same signing key, otherwise a dishonest server could mark someone's credits.
Clients refuse any key whose fingerprint is not this one:

```
8f2b1eb3c205c6f566c0ef136fd7e3fcd04bb9c885dd438b34f51e9c62b5632d
```

## What Mycel can and cannot see

| | Mycel |
|---|---|
| Your messages and the AI's answers | **Never**: decrypted only inside the verified enclave |
| Your IP address while chatting | **No**: requests arrive through Tor |
| Which account paid for which chat | **No**: anonymous credits break the link |
| Your email, name or phone number | **Never asked** |
| That someone loaded the website | Yes, like any website |
| How many tokens an account used | Yes, to bill it: estimated from encrypted sizes, no content |

What a **node operator** sees: that a connection to a Tor relay is open, and how many bytes pass. The
traffic inside is Tor's encrypted link, which carries the end-to-end encrypted message. A node never
sees a message, never runs the AI and never learns who you are.

## Known limits

We prefer an honest list to a big promise. Today:

- **Sizes and timing are visible.** Requests are not yet padded to fixed sizes, so an observer of the
  gateway can see how big a request is and when it happens. Padding and batching are on the roadmap.
- **Payment timing.** If you move credits to your chat account and start talking right away, a
  powerful observer could try to link the two by timing. Waiting a while between the two helps.
- **Deposits are on a public chain** when you pay in USDC. Shielded ZEC and XMR are available for
  more private deposits.
- **Hardware trust.** Confidential computing relies on Intel and NVIDIA. A flaw in their hardware or
  signing keys would weaken the guarantee. This is the same trust any confidential-computing system
  makes.
- **Serving the app.** The website itself is served by Mycel, so Mycel sees that an IP address loaded
  it (not what that person says afterwards).

We use the words "encrypted end to end, Mycel does not see who sends what", and never "100% anonymous".

## Verify, don't trust

- Read the code: everything that touches your data is in this repository, under AGPL-3.0.
- Run the CLI: `mycel attest <model>` prints the full enclave report for you to check.
- Check reward splits: see [economics](economics.md#check-the-numbers-yourself).

Found a security issue? Please report it privately to **mycellrgh@proton.me** instead of opening a
public issue.
