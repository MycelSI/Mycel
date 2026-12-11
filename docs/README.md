# Mycel documentation

Mycel is an AI chat and API that no one can read, not even Mycel. These pages explain how it works,
how the community network of nodes is built and rewarded, and where the money goes.

| Page | For | What you will learn |
|---|---|---|
| [Privacy and security](privacy.md) | Everyone | What is encrypted, who can see what, how to verify it yourself, and the limits we know about |
| [Mining: run a Mycel node](mining.md) | Node operators | What a node does, how to install it, how it is checked and scored |
| [Economics and the Mycel token](economics.md) | Users, miners, anyone curious | Where each dollar goes, the 25% miners pool, buybacks, token fees |

## The whole picture in one diagram

```mermaid
flowchart LR
    U["User<br/><sub>pays in crypto,<br/>encrypts on device</sub>"] -- "Tor in the page" --> N["Mycel nodes<br/><sub>run by the community</sub>"]
    N --> G["Mycel gateway<br/><sub>relays sealed bytes,<br/>bills usage</sub>"]
    G --> E["GPU enclave<br/><sub>the only place a<br/>message is decrypted</sub>"]
    G -. "25% of the margin" .-> P["Miners pool<br/><sub>shared every Monday</sub>"]
    P -. "bought back in<br/>the Mycel token" .-> N
```

1. A user's device checks a GPU enclave's hardware proof, then encrypts the message for that enclave
   alone.
2. The message travels through Tor. Its first hop is a **Mycel node**, a computer run by someone in
   the community.
3. The gateway forwards bytes it cannot read, and bills the account by size.
4. On every paid answer, **25% of Mycel's margin goes to the miners pool**. Every week the pool is
   split between node operators according to the work their nodes did, and paid in the Mycel token.

## In short

- **Private by construction.** Messages are decrypted only inside hardware that proves what software
  it runs. Mycel sees sealed bytes, never content.
- **Hard to link.** Tor hides who is talking. Anonymous credits (blind signatures) hide which payment
  belongs to which chat.
- **Run by its users.** Anyone can run a node on an ordinary computer, behind any home router, and earn
  a share of the revenue.
- **Checkable.** The code is open source (AGPL-3.0), enclave proofs are verified on your device, and
  reward splits are published every week with a Merkle root anyone can recompute.
