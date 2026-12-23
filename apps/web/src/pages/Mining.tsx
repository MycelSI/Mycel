// Mining : les nœuds Mycel de l'utilisateur, sur un ou plusieurs portefeuilles.
//
// Les portefeuilles suivis sont gardés sur l'appareil (données locales chiffrées), jamais liés
// au compte de discussion côté Mycel : les mesures sont publiques et demandées par adresse.
// Enregistrement d'un nœud : le lien affiché par le nœud ouvre cet onglet prérempli ; le
// portefeuille signe un message (aucune transaction), Mycel vérifie que le nœud répond.
import { useCallback, useEffect, useMemo, useState } from 'react'
import { useApp } from '../lib/app'
import { API_URL, errorText } from '../lib/core'
import { signWith } from '../lib/wallet'
import { findWallet } from '../lib/wallet-find'

type NodeStats = {
  node: string
  host: string
  online: boolean
  registered_at: number
  last_check: number | null
  uptime_24h: number | null
  uptime_7d: number | null
  uptime_30d: number | null
  connections_24h: number
  bytes_24h: number
  share_7d: number | null
}

type Summary = { online: number; registered: number; operators: number; connections_24h: number }

type Rewards = {
  current: { week: number; end: number; pool_usd: number; share: number; estimate_usd: number }
  earned_usd: number
  paid_usd: number
  pending_usd: number
  min_payout_usd: number
  excluded?: boolean
  history: { week: number; start: number; share: number; usd: number }[]
}

type Overview = { share_of_margin: number; current: { pool_usd: number; end: number } }

const money = (v: number) =>
  v === 0 ? '$0' : v >= 100 ? `$${v.toFixed(0)}` : v >= 1 ? `$${v.toFixed(2)}` : `$${v.toFixed(4)}`
const day = (t: number) => new Date(t * 1000).toLocaleDateString(undefined, { day: 'numeric', month: 'short' })
const left = (t: number) => {
  const h = Math.max(0, Math.round((t - Date.now() / 1000) / 3600))
  return h >= 48 ? `${Math.round(h / 24)} days left` : `${h} h left`
}

const SITE = 'https://mycels.xyz'
const isWallet = (w: string) => /^0x[0-9a-fA-F]{40}$/.test(w)
const short = (w: string) => `${w.slice(0, 6)}…${w.slice(-4)}`
const pct = (v: number | null | undefined) => (v === null || v === undefined ? '—' : `${(v * 100).toFixed(v < 0.1 ? 2 : 1)}%`)
const ago = (t: number | null) => {
  if (!t) return 'never'
  const m = Math.max(0, Math.round((Date.now() / 1000 - t) / 60))
  return m < 1 ? 'just now' : m < 60 ? `${m} min ago` : `${Math.round(m / 60)} h ago`
}
const data = (n: number) => (n >= 1e9 ? `${(n / 1e9).toFixed(2)} GB` : n >= 1e6 ? `${(n / 1e6).toFixed(1)} MB` : `${Math.round(n / 1e3)} KB`)

/** Le message signé : identique, caractère pour caractère, à celui que vérifie la passerelle. */
function registrationMessage(url: string, node: string, wallet: string, issued: number) {
  return `Mycel node registration\nurl: ${url}\nnode: ${node}\nwallet: ${wallet}\nissued: ${issued}`
}

async function apiError(r: Response) {
  const j = await r.json().catch(() => null)
  return (j?.error?.message ?? j?.detail ?? `error ${r.status}`) as string
}

function Stat({ label, value, hint }: { label: string; value: string; hint?: string }) {
  return (
    <div className="rounded-lg border border-rule/70 p-4" title={hint}>
      <p className="text-[11px] uppercase tracking-[0.14em] text-faint">{label}</p>
      <p className="mt-1.5 font-mono text-[18px] text-ink">{value}</p>
    </div>
  )
}

/** Enregistrement d'un nœud à partir du lien qu'il affiche. */
function Register({ node, url, wallet, onDone }: { node: string; url: string; wallet: string; onDone: (w: string) => void }) {
  const { session } = useApp()
  const [busy, setBusy] = useState(false)
  const [done, setDone] = useState(false)
  const [error, setError] = useState('')

  const sign = async () => {
    setError('')
    setBusy(true)
    try {
      const w = await findWallet(session.walletName)
      if (!w) throw new Error('No browser wallet found. Open the app in a browser with your wallet extension (MetaMask, Rabby…).')
      const issued = Math.floor(Date.now() / 1000)
      const { signature, address } = await signWith(w.provider, registrationMessage(url, node, wallet, issued))
      if (address.toLowerCase() !== wallet) {
        throw new Error(`Switch your wallet to ${short(wallet)}: this node was set up for that address.`)
      }
      const r = await fetch(`${API_URL}/mycel/nodes/register`, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ url, node, wallet, issued, signature }),
      })
      if (!r.ok) throw new Error(await apiError(r))
      setDone(true)
      onDone(wallet)
      history.replaceState(null, '', '/mining')
    } catch (e) {
      setError(errorText(e))
    } finally {
      setBusy(false)
    }
  }

  return (
    <div className="card mt-8 border-mint/40 p-6">
      <p className="label">Register a node</p>
      <dl className="mt-4 grid gap-2 font-mono text-[13px] sm:grid-cols-[110px_1fr]">
        <dt className="text-faint">Address</dt>
        <dd className="break-all text-ink">{url}</dd>
        <dt className="text-faint">Node</dt>
        <dd className="break-all text-ink">{node}</dd>
        <dt className="text-faint">Wallet</dt>
        <dd className="break-all text-ink">{wallet}</dd>
      </dl>
      {done ? (
        <p className="mt-5 text-[14px] text-mint">✓ Registered. Mycel reached your node: it is now offered to people entering Tor.</p>
      ) : (
        <>
          <p className="mt-5 text-[14px] text-mute">
            Your wallet signs a short message that links this node to your address. No transaction, no fee. Mycel then
            connects to the node to check it relays to Tor.
          </p>
          <button type="button" className="btn mt-5" disabled={busy} onClick={sign}>
            {busy ? 'Checking your node…' : 'Sign with my wallet'}
          </button>
        </>
      )}
      {error && <p className="mt-4 text-[13px] text-red-300">{error}</p>}
    </div>
  )
}

function WalletCard({ wallet, onRemove }: { wallet: string; onRemove: () => void }) {
  const [nodes, setNodes] = useState<NodeStats[] | null>(null)
  const [rewards, setRewards] = useState<Rewards | null>(null)
  const [error, setError] = useState('')

  const load = useCallback(async () => {
    try {
      const r = await fetch(`${API_URL}/mycel/nodes/stats?wallet=${wallet}`)
      if (!r.ok) throw new Error(await apiError(r))
      const j = (await r.json()) as { nodes: NodeStats[]; rewards?: Rewards }
      setNodes(j.nodes)
      setRewards(j.rewards ?? null)
      setError('')
    } catch (e) {
      setError(errorText(e))
    }
  }, [wallet])

  useEffect(() => {
    void load()
    const t = setInterval(load, 60_000)
    return () => clearInterval(t)
  }, [load])

  const total = useMemo(() => {
    const n = nodes ?? []
    const avg = (k: 'uptime_7d') => {
      const v = n.map((x) => x[k]).filter((x): x is number => x !== null)
      return v.length ? v.reduce((a, b) => a + b, 0) / v.length : null
    }
    return {
      online: n.filter((x) => x.online).length,
      uptime: avg('uptime_7d'),
      connections: n.reduce((a, x) => a + x.connections_24h, 0),
      bytes: n.reduce((a, x) => a + x.bytes_24h, 0),
      share: n.length ? n.reduce((a, x) => a + (x.share_7d ?? 0), 0) : null,
    }
  }, [nodes])

  return (
    <div className="card mt-4 p-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <p className="font-mono text-[14px] text-ink" title={wallet}>
          {short(wallet)}
        </p>
        <button type="button" className="text-[12px] text-faint transition hover:text-ink" onClick={onRemove}>
          Stop following
        </button>
      </div>
      {error && <p className="mt-3 text-[13px] text-red-300">{error}</p>}
      {nodes === null && !error && <p className="mt-4 text-[13px] text-faint">Loading…</p>}
      {nodes && nodes.length === 0 && (
        <p className="mt-4 text-[13px] text-mute">No node registered for this wallet yet. Install one below, then open the link it shows.</p>
      )}
      {nodes && nodes.length > 0 && (
        <>
          <div className="mt-4 grid grid-cols-2 gap-3 sm:grid-cols-4">
            <Stat label="Nodes online" value={`${total.online} / ${nodes.length}`} />
            <Stat label="Uptime 7 days" value={pct(total.uptime)} hint="Share of Mycel's checks (every 10 min) that succeeded" />
            <Stat label="Connections 24 h" value={String(total.connections)} hint="People who entered Tor through your nodes (reported by the nodes)" />
            <Stat label="Data 24 h" value={data(total.bytes)} hint="Encrypted traffic relayed (reported by the nodes)" />
          </div>
          <div className="mt-4 overflow-x-auto rounded-lg border border-rule/70">
            <table className="w-full text-left text-[13px]">
              <thead className="text-faint">
                <tr className="border-b border-rule/70">
                  <th className="px-3 py-2.5 font-normal">Node</th>
                  <th className="px-3 py-2.5 font-normal">Status</th>
                  <th className="px-3 py-2.5 font-normal">24 h</th>
                  <th className="px-3 py-2.5 font-normal">7 d</th>
                  <th className="px-3 py-2.5 font-normal">30 d</th>
                  <th className="px-3 py-2.5 font-normal">Connections</th>
                  <th className="px-3 py-2.5 font-normal">Data</th>
                  <th className="px-3 py-2.5 font-normal">Checked</th>
                </tr>
              </thead>
              <tbody>
                {nodes.map((n) => (
                  <tr key={n.node} className="border-b border-rule/50 last:border-0">
                    <td className="px-3 py-2.5">
                      <p className="text-ink">{n.host}</p>
                      <p className="font-mono text-[11px] text-faint">{n.node.slice(0, 12)}…</p>
                    </td>
                    <td className={`px-3 py-2.5 ${n.online ? 'text-mint' : 'text-red-300'}`}>{n.online ? '● Online' : '○ Offline'}</td>
                    <td className="px-3 py-2.5 font-mono">{pct(n.uptime_24h)}</td>
                    <td className="px-3 py-2.5 font-mono">{pct(n.uptime_7d)}</td>
                    <td className="px-3 py-2.5 font-mono">{pct(n.uptime_30d)}</td>
                    <td className="px-3 py-2.5 font-mono">{n.connections_24h}</td>
                    <td className="px-3 py-2.5 font-mono">{data(n.bytes_24h)}</td>
                    <td className="px-3 py-2.5 text-mute">{ago(n.last_check)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </>
      )}
      {rewards && (
        <>
          <p className="mt-6 text-[11px] uppercase tracking-[0.14em] text-faint">Revenue</p>
          {rewards.excluded && (
            <p className="mt-2 text-[13px] text-mute">
              This is a node run by Mycel: it serves users like any other node, but takes no share of the miners pool — its
              share goes to the other miners.
            </p>
          )}
          <div className="mt-2 grid grid-cols-2 gap-3 sm:grid-cols-4">
            <Stat
              label="This week (estimate)"
              value={money(rewards.current.estimate_usd)}
              hint={`Your share so far (${pct(rewards.current.share)}) of this week's miners pool (${money(rewards.current.pool_usd)}). Final on ${day(rewards.current.end)}.`}
            />
            <Stat label="Your share this week" value={pct(rewards.current.share)} hint={left(rewards.current.end)} />
            <Stat label="Earned" value={money(rewards.earned_usd)} hint="Closed weeks, in USDC value" />
            <Stat label="Paid in token" value={money(rewards.paid_usd)} hint="Sent to this wallet" />
          </div>
          <p className="mt-2 text-[12px] text-faint">
            Earnings are paid to this wallet in the Mycel token (MYCEL on Robinhood Chain, 
            <span className="break-all font-mono">0x849f7c6c02418c92e28f02b068ddd4989c4e53b9</span>), bought with the USDC earned. Amounts under {money(rewards.min_payout_usd)} roll over to the next payment. Token fees are
            also shared among miners, by the same weekly shares.
          </p>
          {rewards.history.length > 0 && (
            <div className="mt-3 overflow-x-auto rounded-lg border border-rule/70">
              <table className="w-full text-left text-[13px]">
                <thead className="text-faint">
                  <tr className="border-b border-rule/70">
                    <th className="px-3 py-2.5 font-normal">Week</th>
                    <th className="px-3 py-2.5 font-normal">Share of the network</th>
                    <th className="px-3 py-2.5 font-normal">Earned</th>
                  </tr>
                </thead>
                <tbody>
                  {rewards.history.map((h) => (
                    <tr key={h.week} className="border-b border-rule/50 last:border-0">
                      <td className="px-3 py-2.5 text-mute">{day(h.start)}</td>
                      <td className="px-3 py-2.5 font-mono">{pct(h.share)}</td>
                      <td className="px-3 py-2.5 font-mono">{money(h.usd)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </>
      )}
    </div>
  )
}

const downloads: [os: string, file: string, ready: boolean][] = [
  ['Windows', 'mycel-node-windows-x86_64.exe', true],
  ['Linux', 'mycel-node-linux-x86_64', true],
  ['Linux ARM (Raspberry Pi)', 'mycel-node-linux-aarch64', false],
  ['macOS (Apple silicon)', 'mycel-node-macos-arm64', false],
  ['macOS (Intel)', 'mycel-node-macos-x86_64', false],
]

export default function Mining() {
  const { data: local, update } = useApp()
  const wallets = local.mining?.wallets ?? []
  const [adding, setAdding] = useState('')
  const [error, setError] = useState('')
  const [summary, setSummary] = useState<Summary | null>(null)
  const [overview, setOverview] = useState<Overview | null>(null)

  const q = new URLSearchParams(location.search)
  const reg = {
    node: (q.get('node') ?? '').toUpperCase(),
    url: q.get('url') ?? '',
    wallet: (q.get('wallet') ?? '').toLowerCase(),
  }
  const registering = /^[0-9A-F]{40}$/.test(reg.node) && /^wss:\/\/[^/]+\/tor$/.test(reg.url) && isWallet(reg.wallet)

  useEffect(() => {
    fetch(`${API_URL}/mycel/nodes/summary`)
      .then((r) => (r.ok ? r.json() : null))
      .then(setSummary)
      .catch(() => {})
    fetch(`${API_URL}/mycel/nodes/rewards`)
      .then((r) => (r.ok ? r.json() : null))
      .then(setOverview)
      .catch(() => {})
  }, [])

  const follow = (w: string) => {
    const a = w.trim().toLowerCase()
    if (!isWallet(a)) {
      setError('Enter a wallet address: 0x followed by 40 characters.')
      return false
    }
    setError('')
    update((d) => {
      const list = d.mining?.wallets ?? []
      return list.includes(a) ? d : { ...d, mining: { wallets: [...list, a] } }
    })
    return true
  }
  const unfollow = (w: string) => update((d) => ({ ...d, mining: { wallets: (d.mining?.wallets ?? []).filter((x) => x !== w) } }))

  const connectWallet = async () => {
    try {
      const w = await findWallet()
      if (!w) throw new Error('No browser wallet found.')
      const accounts = (await w.provider.request({ method: 'eth_requestAccounts' })) as string[]
      for (const a of accounts ?? []) follow(a)
    } catch (e) {
      setError(errorText(e))
    }
  }

  return (
    <div className="scroll-thin h-full overflow-y-auto">
      <div className="mx-auto max-w-[980px] px-6 py-10">
        <p className="label">Mining</p>
        <h1 className="mt-3 text-3xl font-medium tracking-tight">Your Mycel nodes.</h1>
        <p className="mt-3 max-w-2xl text-[15px] leading-relaxed text-mute">
          A node is a door into the Tor network for Mycel users. It relays encrypted bytes only: it never sees a message and
          never runs the AI. Follow as many wallets as you like — the list stays on this device and is never linked to your
          chat account.
        </p>
        {summary && (
          <p className="mt-4 font-mono text-[13px] text-mint">
            ● {summary.online} node{summary.online === 1 ? '' : 's'} online · {summary.operators} operator
            {summary.operators === 1 ? '' : 's'} · {summary.connections_24h} connections in 24 h
          </p>
        )}
        {overview && (
          <p className="mt-1 font-mono text-[13px] text-mute">
            Miners pool this week: {money(overview.current.pool_usd)} · {Math.round(overview.share_of_margin * 100)}% of
            Mycel&apos;s margin, shared every Monday
          </p>
        )}

        {registering && <Register {...reg} onDone={follow} />}

        <h2 className="mt-10 text-lg font-medium">Wallets</h2>
        <form
          className="mt-4 flex flex-wrap gap-3"
          onSubmit={(e) => {
            e.preventDefault()
            if (follow(adding)) setAdding('')
          }}
        >
          <input
            value={adding}
            onChange={(e) => setAdding(e.target.value)}
            placeholder="0x… wallet address"
            spellCheck={false}
            className="min-w-0 flex-1 rounded-lg border border-rule bg-transparent px-4 py-2.5 font-mono text-[13px] text-ink outline-none focus:border-mint"
          />
          <button type="submit" className="btn-ghost">
            Follow
          </button>
          <button type="button" className="btn-ghost" onClick={connectWallet}>
            Add from my wallet
          </button>
        </form>
        {error && <p className="mt-3 text-[13px] text-red-300">{error}</p>}
        {wallets.length === 0 && <p className="mt-4 text-[13px] text-faint">No wallet followed yet.</p>}
        {wallets.map((w) => (
          <WalletCard key={w} wallet={w} onRemove={() => unfollow(w)} />
        ))}

        <h2 className="mt-12 text-lg font-medium">Run a node</h2>
        <div className="card mt-4 p-5 text-[14px] leading-relaxed text-mute">
          <p>
            Download the program for your computer and open it: a control panel opens in your browser. Connect your wallet,
            start the node, link it to your wallet with a signature, and choose whether it starts with your computer. The
            node opens port 443 on your router by itself (UPnP) and gets its own HTTPS certificate. Open the program again
            any time to see its status, stop it or start it.
          </p>
          <div className="mt-4 grid gap-2 sm:grid-cols-2">
            {downloads.map(([os, file, ready]) =>
              ready ? (
                <a key={file} href={`${SITE}/node/${file}`} className="flex items-center justify-between rounded-lg border border-rule px-4 py-3 text-ink transition hover:border-mint">
                  <span>{os}</span>
                  <span className="text-[12px] text-faint">Download</span>
                </a>
              ) : (
                <span key={file} className="flex items-center justify-between rounded-lg border border-rule/50 px-4 py-3 text-faint">
                  <span>{os}</span>
                  <span className="text-[12px]">Soon</span>
                </span>
              ),
            )}
          </div>
          <p className="mt-4">On a Linux server, one command (with sudo, it also starts with the machine before anyone logs in):</p>
          <code className="mt-2 block overflow-x-auto whitespace-nowrap rounded-lg bg-deep px-4 py-3 font-mono text-[12px] text-ink">
            curl -fsSL {SITE}/node/install.sh | sudo sh -s -- 0xYOUR_WALLET
          </code>
          <p className="mt-4">On a server without a screen, the same from a terminal:</p>
          <ul className="mt-2 space-y-1 font-mono text-[12px] text-ink">
            <li>
              mycel-node view <span className="text-faint">— show the node's status (closing it does not stop the node)</span>
            </li>
            <li>
              mycel-node autostart on|off <span className="text-faint">— start with the machine, or not</span>
            </li>
            <li>
              mycel-node stop <span className="text-faint">— stop it and close the router port; it stays off until you start it</span>
            </li>
            <li>
              mycel-node start <span className="text-faint">— start it again</span>
            </li>
            <li>
              mycel-node uninstall <span className="text-faint">— remove it from this computer</span>
            </li>
          </ul>
          <p className="mt-4 text-[13px] text-faint">
            It works behind any router. When people can reach it directly (port 443 open, which most routers allow
            automatically), it uses that; otherwise — 4G/5G box, two routers, VPN — it switches to WebRTC mode: Mycel introduces
            each user to your node, then they connect directly. Nothing to configure either way.
          </p>
        </div>
      </div>
    </div>
  )
}
