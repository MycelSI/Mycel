# Mining: run a Mycel node

A Mycel node turns an ordinary computer into a **door into Tor** for Mycel users. The more nodes there
are, and the more places they run from, the harder it is to block Mycel or to watch who uses it.
Operators are paid for it: **25% of Mycel's margin** goes to a pool shared between them every week (see
[economics](economics.md)).

"Mining" here means **providing a useful service**, not burning electricity on puzzles. A node uses
very little CPU and a modest amount of bandwidth.

## What a node does, and what it never does

```mermaid
flowchart LR
    B["User's browser<br/><sub>Tor runs in the page</sub>"] -- "WebSocket or WebRTC" --> N["Your node"]
    N -- "TLS link of Tor<br/>(sealed)" --> R["Tor guard relay<br/><sub>picked by the browser</sub>"]
    R --> M["2 more Tor relays"] --> G["Mycel gateway"]
```

The browser picks a Tor guard relay and asks your node to connect it there. Your node checks that the
relay is in the current, signed Tor consensus, then pipes bytes both ways.

| A node does | A node never does |
|---|---|
| Relay encrypted bytes between a user and a Tor relay | See a message: Tor's TLS and Mycel's end-to-end encryption are inside |
| Connect only to guard relays listed in the Tor consensus | Connect anywhere else (it cannot be used as an open proxy) |
| Count connections and bytes, for its own statistics | Log who connected or what was sent |
| Run on any computer, without a GPU | Run the AI model: inference stays in hardware enclaves |

That last point matters. An ordinary computer cannot prove it does not read what it processes, so
Mycel never sends a conversation to one in clear text. Nodes carry sealed traffic only.

## Install

**One program**, no Docker and no Tor install needed. Windows and Linux builds are available now.
macOS and Raspberry Pi builds come from CI.

1. Open the **Mining** tab of the [app](https://app.mycels.xyz/mining) and download the node for your
   system.
2. Start it. On a desktop, a double-click opens the **control panel** in your browser.
3. Enter the wallet address (`0x…`) that should receive rewards.
4. Copy the **registration link** from the panel into the Mining tab, and sign the message with that
   wallet. It is a signature, not a transaction: **no gas, no fee**.

That is all. The node then:

- starts with your computer, and restarts itself if it crashes;
- opens port 443 on your router by itself (UPnP), and gets an HTTPS certificate (Let's Encrypt, on a
  `<your-ip>.sslip.io` name, or your own domain);
- falls back to **WebRTC mode** when it cannot be reached from the internet (no UPnP, carrier-grade
  NAT, strict router). Mycel introduces each user to your node, then they connect directly. It works
  behind any router.

On Windows the node needs no administrator rights. It does not touch the firewall or scheduled tasks:
Windows asks for network access itself on first start.

### Commands

Everything in the panel is also available in a terminal:

| Command | What it does |
|---|---|
| `mycel-node setup <wallet>` | Install for this wallet, start, and launch with the system |
| `mycel-node panel` | Open the control panel in the browser |
| `mycel-node view` | Show the node's status in the terminal |
| `mycel-node link` | Print the registration link for the Mining tab |
| `mycel-node start` / `stop` | Start, or stop and close the router port. A stopped node stays off, even after a reboot, until you start it again |
| `mycel-node autostart on\|off` | Launch with the system, or not |
| `mycel-node uninstall` | Remove the node from this computer |

Closing the panel or the terminal view does not stop the node.

## How your node is checked

Mycel does not take a node's word for its work. Every **10 minutes**, the gateway checks each
registered node:

- **Direct mode:** the gateway connects to the node exactly as a browser would, asks it to reach a
  real Tor guard relay, and requires a TLS answer from that relay. It also checks that the node
  answers with the same node id and wallet it registered with, so nobody can register someone else's
  node.
- **WebRTC mode:** the node must be present and polling for users at Mycel's introduction service,
  with the secret it registered.

Each check passed counts. Results are kept per hour, for 90 days. Nothing about users is recorded: a
check is a test connection, not someone's traffic.

A node counts as **online** if its last check passed less than 30 minutes ago. A node with no passed
check for 30 days is removed. One wallet can register up to 50 nodes.

## How rewards are scored

Every **Monday at 00:00 UTC**, the past week's miners pool is split between wallets by score:

```
node score   = checks passed during the week × (1 + traffic bonus)
traffic bonus = 0.25 × min(1, node's connections ÷ average connections of all nodes)
wallet score = sum of its nodes' scores
wallet share = wallet score ÷ total score of the network
```

- **Uptime is the base.** Checks run every 10 minutes, so a node online all week passes about 1,008.
- **One share per IP address.** If several nodes share an IP address, only the one with the most
  passed checks counts. Running ten nodes on one connection earns the same as running one. Spreading
  real nodes across real places is what pays.
- **Traffic bonus, capped at +25%.** A node that serves as many connections as the average node gets
  the full bonus. The cap is there because traffic is reported by the node itself and cannot be fully
  verified, while checks are measured by Mycel.
- **Mycel's own nodes earn nothing.** They serve users and count in the measurements, but their share
  goes to the other miners.

### Example

A week where the pool is $400 and three wallets mine:

| Wallet | Checks passed | Connections vs. average | Bonus | Score | Share | Earned |
|---|---|---|---|---|---|---|
| A: one node, on all week | 1,008 | 150% | +25% | 1,260 | 47.0% | $188.06 |
| B: one node, on half the week | 504 | 60% | +15% | 580 | 21.6% | $86.57 |
| C: two nodes on two connections, a third of the week each | 2 × 336 | 100% | +25% | 840 | 31.3% | $125.37 |
| **Total** | | | | **2,680** | **100%** | **$400** |

The shares always add up to the whole pool.

## Follow your node

The **Mining** tab of the app shows, for each wallet you follow: your nodes and whether they are
online, uptime over 24 hours, 7 days and 30 days, connections and traffic, this week's estimated share
and earnings, and the history of closed weeks.

Public data is also available from the gateway:

| Endpoint | Content |
|---|---|
| `GET /mycel/nodes/summary` | Network overview |
| `GET /mycel/nodes/stats` | Per-node statistics |
| `GET /mycel/nodes/rewards` | Current week's pool, and the closed weeks with their Merkle roots |
| `GET /mycel/nodes/rewards/{week}` | Full split of a closed week, with a Merkle proof per wallet |

How payouts work and how to check them: [economics](economics.md).
