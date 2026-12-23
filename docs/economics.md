# Economics and the Mycel token

Mycel earns money the boring way: **people pay for AI answers**. This page follows each dollar, from
a user's deposit to the miners' wallets, and explains the role of the Mycel token.

> **Status (December 2026).** The miners pool is live: it accrues on every paid answer and is split
> every week. **The Mycel token is live:** MYCEL, an ERC-20 token on Robinhood Chain, contract
> `0x849f7c6c02418c92e28f02b068ddd4989c4e53b9` (18 decimals, total supply 1,000,000,000). Earnings recorded before the launch, in USD value,
> are kept for miners and paid in MYCEL. The numbers on this page describe how the system works. They are not a
> promise of any amount: what miners earn depends on how much Mycel is used.

## 1. What a user pays

Users prepay a balance in crypto (USDC on Ethereum, USDG on Robinhood Chain, ZEC or XMR through an
exchange service). Each answer is debited from that balance:

| Model size | Price for the user |
|---|---|
| Small models | 2 × Chutes' price |
| Large models (input at $0.80 per million tokens or more) | 1.5 × Chutes' price |

Network, bridge and exchange fees are added to the deposit and paid by the user: a $100 credit may cost
about $105 to send. **Mycel takes no commission on deposits.** Its only income is the margin on answers.

## 2. Where each dollar goes

Every debit is split the moment it happens:

```mermaid
flowchart LR
    R["User pays"] --> C["Chutes<br/><sub>GPU cost, paid in TAO</sub>"]
    R --> M["Margin"]
    M -- "75%" --> Y["Mycel<br/><sub>servers, development,<br/>operations</sub>"]
    M -- "25%" --> P["Miners pool"]
```

**Example.** A user spends $1.00 on a small model:

| | Amount |
|---|---|
| Chutes (GPU cost) | $0.50 |
| Margin | $0.50 |
| → Mycel (75%) | $0.375 |
| → **Miners pool (25%)** | **$0.125** |

On a large model, $1.00 spent leaves $0.333 of margin, so $0.083 goes to the pool.

Only **daily totals for the whole network** are kept (revenue, Chutes, Mycel, miners). Nothing is
stored per request or per user to compute rewards.

## 3. The weekly split

Every Monday at 00:00 UTC, the past week's pool is split between node operators by score: uptime
checked by Mycel, one share per IP address, and a traffic bonus capped at +25%. The details and an
example are on the [mining page](mining.md#how-rewards-are-scored).

- If no node was online during a week, the pool **rolls over** to the next week. It is never kept by
  Mycel.
- Mycel's own nodes take no share: their part goes to the other miners.
- The split is published with a **Merkle root**, so anyone can check it (see below).

## 4. Payout: buybacks in the Mycel token

Miners are not paid in dollars. Each week, the USDC earned by the pool is used to **buy the Mycel
token on the open market** (a decentralized exchange), and the tokens bought are sent to each miner's
wallet, according to the published shares.

```mermaid
flowchart LR
    P["Weekly pool<br/><sub>in USDC</sub>"] --> D["Buy the Mycel token<br/><sub>on a DEX</sub>"]
    D --> W["Sent to each miner's wallet<br/><sub>by published share</sub>"]
```

Why it is designed this way:

- **Rewards come from real revenue, not from printing.** Tokens paid to miners are bought on the
  market with money users paid for answers. No new tokens are created to pay miners.
- **Usage turns into buying.** The more people use Mycel, the bigger the pool, and the more tokens are
  bought each week.
- **Miners are part of the network they serve.** Holding the token ties operators to Mycel's growth.

Practical rules:

- Amounts **under $5** roll over to the next payment, so gas fees never eat a small reward.
- Earnings made **before the token launched** are kept and paid out in MYCEL.
- Purchases are planned to be spread over time, with slippage limits, so that buying does not move the
  price abruptly.
- Payouts go out in batches, to the wallet that registered the node. These payouts are public on the
  blockchain, like any token transfer.

## 5. Token fees: also for miners

The Mycel token itself collects fees. **100% of those fees go to miners**, split by the same weekly
shares that Mycel publishes for the pool. Mycel never holds them: the token is created from a separate
address, and Mycel's role is limited to publishing the shares.

So a miner earns from two sources, both distributed by the same score:

| Source | Paid by | Share for miners |
|---|---|---|
| Miners pool | 25% of Mycel's margin on every paid answer | 100% of the pool |
| Token fees | Activity on the Mycel token | 100% of the fees |

## Check the numbers yourself

Every closed week is public:

```
GET https://api.mycels.xyz/mycel/nodes/rewards           # pools and Merkle roots of past weeks
GET https://api.mycels.xyz/mycel/nodes/rewards/{week}    # full split of one week, with proofs
```

Each wallet's line has its share in millionths (`share_ppm`), its USDC amount and a Merkle proof. The
tree works like this:

- **Leaf:** `keccak256(bytes.concat(keccak256(abi.encode(address wallet, uint256 share_ppm))))`, the
  leaf format of OpenZeppelin's `StandardMerkleTree`.
- **Tree:** leaves in the order the endpoint lists them, hashed in pairs. Each pair is sorted before
  hashing (`keccak256(min ‖ max)`), and an odd last node moves up unchanged.
- **Proofs** verify with OpenZeppelin's `MerkleProof.verify(proof, root, leaf)`, so a payout contract
  can check them on chain.

Recompute the root from the published list. If it matches, the split you see is the one Mycel
committed to, for every miner.

The pool itself comes from Mycel's billing. Its inputs (prices, multipliers, the 25% share) are in the
open-source code: [`services/mycel-gateway/src/billing.rs`](../services/mycel-gateway/src/billing.rs)
and [`nodes.rs`](../services/mycel-gateway/src/nodes.rs).

## Good to know

- **No guaranteed income.** The pool is a share of real margin. A quiet week means a small pool.
- **Parameters can change.** The 25% share, the scoring and the minimum payout may evolve as the
  network grows. Changes will be made in the open-source code and announced.
- **The token is a way to pay miners**, not an investment product. Nothing on this page is financial
  advice.
