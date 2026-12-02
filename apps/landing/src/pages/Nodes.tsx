// Nœuds Mycel : installation, enregistrement (signature du portefeuille), suivi par adresse.
import { useEffect, useState } from 'react'
import { PageHead } from '../components/parts'
import { Link, useTitle } from '../router'

const API = 'https://api.mycels.xyz'
const INSTALL = 'curl -fsSL https://mycels.xyz/node/install.sh | sh -s -- 0xYOUR_WALLET'

type NodeStats = {
  fingerprint: string
  host: string
  online: boolean
  registered_at: number
  last_check: number | null
  uptime_24h: number | null
  uptime_7d: number | null
}

type Eip1193 = { request: (a: { method: string; params?: unknown[] }) => Promise<unknown> }

const isWallet = (w: string) => /^0x[0-9a-fA-F]{40}$/.test(w)
const pct = (v: number | null) => (v === null ? '—' : `${Math.round(v * 100)}%`)
const ago = (t: number | null) => {
  if (!t) return 'never'
  const m = Math.max(0, Math.round((Date.now() / 1000 - t) / 60))
  return m < 1 ? 'just now' : m < 60 ? `${m} min ago` : `${Math.round(m / 60)} h ago`
}

/** Le message signé : identique, caractère pour caractère, à celui que vérifie la passerelle. */
function registrationMessage(bridge: string, fingerprint: string, wallet: string, issued: number) {
  return `Mycel node registration\nbridge: ${bridge}\nfingerprint: ${fingerprint}\nwallet: ${wallet}\nissued: ${issued}`
}

function toHex(text: string) {
  return '0x' + Array.from(new TextEncoder().encode(text), (b) => b.toString(16).padStart(2, '0')).join('')
}

async function apiError(r: Response) {
  const j = await r.json().catch(() => null)
  return (j?.error?.message ?? j?.detail ?? `error ${r.status}`) as string
}

function Copy({ text }: { text: string }) {
  const [done, setDone] = useState(false)
  return (
    <button
      type="button"
      className="shrink-0 rounded-full border border-slate px-3 py-1 text-[13px] text-mute transition hover:text-ink"
      onClick={() => navigator.clipboard.writeText(text).then(() => {
        setDone(true)
        setTimeout(() => setDone(false), 1500)
      })}
    >
      {done ? 'Copied' : 'Copy'}
    </button>
  )
}

function Register({ bridge, fingerprint, wallet }: { bridge: string; fingerprint: string; wallet: string }) {
  const [state, setState] = useState<'idle' | 'busy' | 'done'>('idle')
  const [error, setError] = useState('')
  const eth = (window as unknown as { ethereum?: Eip1193 }).ethereum

  const sign = async () => {
    setError('')
    if (!eth) {
      setError('No browser wallet found. Open this page in a browser with your wallet extension (MetaMask, Rabby…).')
      return
    }
    setState('busy')
    try {
      const accounts = (await eth.request({ method: 'eth_requestAccounts' })) as string[]
      const account = accounts.find((a) => a.toLowerCase() === wallet)
      if (!account) throw new Error(`Switch your wallet to ${wallet}: this node was installed for that address.`)
      const issued = Math.floor(Date.now() / 1000)
      const message = registrationMessage(bridge, fingerprint, wallet, issued)
      const signature = (await eth.request({ method: 'personal_sign', params: [toHex(message), account] })) as string
      const r = await fetch(`${API}/mycel/nodes/register`, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ bridge, fingerprint, wallet, issued, signature }),
      })
      if (!r.ok) throw new Error(await apiError(r))
      setState('done')
    } catch (e) {
      setState('idle')
      const m = e instanceof Error ? e.message : String((e as { message?: string })?.message ?? e)
      setError(/reject|denied/i.test(m) ? 'Cancelled in your wallet.' : m)
    }
  }

  return (
    <section className="mx-auto mb-14 max-w-6xl px-6">
      <div className="rounded-xl border border-glow/40 bg-deep/60 p-6">
        <p className="label">Register this node</p>
        <dl className="mt-4 grid gap-2 font-mono text-[13px] sm:grid-cols-[120px_1fr]">
          <dt className="text-faint">Address</dt>
          <dd className="break-all text-ink">{bridge}</dd>
          <dt className="text-faint">Tor bridge</dt>
          <dd className="break-all text-ink">{fingerprint}</dd>
          <dt className="text-faint">Wallet</dt>
          <dd className="break-all text-ink">{wallet}</dd>
        </dl>
        {state === 'done' ? (
          <p className="mt-5 text-[15px] text-mint">
            ✓ Registered. Mycel reached your node and will now offer it to people connecting through Tor.
          </p>
        ) : (
          <>
            <p className="mt-5 max-w-2xl text-[15px] text-mute">
              Your wallet signs a short message: it links this node to your address. No transaction, no fee,
              and your private key never leaves your wallet. Mycel then connects to the node to check it works.
            </p>
            <button
              type="button"
              disabled={state === 'busy'}
              onClick={sign}
              className="mt-5 rounded-full bg-ink px-6 py-3 text-[15px] font-medium text-night transition hover:bg-glow disabled:opacity-60"
            >
              {state === 'busy' ? 'Checking your node…' : 'Sign with my wallet'}
            </button>
          </>
        )}
        {error && <p className="mt-4 text-[14px] text-red-300">{error}</p>}
      </div>
    </section>
  )
}

function Dashboard({ initial }: { initial: string }) {
  const [wallet, setWallet] = useState(initial)
  const [nodes, setNodes] = useState<NodeStats[] | null>(null)
  const [error, setError] = useState('')

  const load = async (w: string) => {
    setError('')
    setNodes(null)
    if (!isWallet(w)) {
      setError('Enter a wallet address (0x followed by 40 characters).')
      return
    }
    const r = await fetch(`${API}/mycel/nodes/stats?wallet=${w}`).catch(() => null)
    if (!r?.ok) {
      setError(r ? await apiError(r) : 'Mycel could not be reached. Try again in a moment.')
      return
    }
    setNodes(((await r.json()) as { nodes: NodeStats[] }).nodes)
    history.replaceState(null, '', `/nodes?wallet=${w.toLowerCase()}`)
  }

  useEffect(() => {
    if (isWallet(initial)) void load(initial)
  }, [initial])

  return (
    <section className="mx-auto max-w-6xl px-6">
      <h2 className="text-2xl font-medium tracking-tight">Your nodes</h2>
      <form
        className="mt-5 flex flex-wrap gap-3"
        onSubmit={(e) => {
          e.preventDefault()
          void load(wallet.trim())
        }}
      >
        <input
          value={wallet}
          onChange={(e) => setWallet(e.target.value)}
          placeholder="0x… wallet address"
          spellCheck={false}
          className="min-w-0 flex-1 rounded-full border border-slate bg-transparent px-5 py-3 font-mono text-[14px] text-ink outline-none focus:border-glow"
        />
        <button type="submit" className="rounded-full border border-slate px-6 py-3 text-[15px] text-ink transition hover:border-glow">
          Show
        </button>
      </form>
      {error && <p className="mt-4 text-[14px] text-red-300">{error}</p>}
      {nodes && nodes.length === 0 && (
        <p className="mt-6 text-[15px] text-mute">No node registered for this address yet.</p>
      )}
      {nodes && nodes.length > 0 && (
        <div className="mt-6 overflow-x-auto rounded-xl border border-rule">
          <table className="w-full text-left text-[14px]">
            <thead className="text-faint">
              <tr className="border-b border-rule">
                <th className="px-4 py-3 font-normal">Node</th>
                <th className="px-4 py-3 font-normal">Status</th>
                <th className="px-4 py-3 font-normal">Uptime 24 h</th>
                <th className="px-4 py-3 font-normal">Uptime 7 days</th>
                <th className="px-4 py-3 font-normal">Last check</th>
              </tr>
            </thead>
            <tbody>
              {nodes.map((n) => (
                <tr key={n.fingerprint} className="border-b border-rule/70 last:border-0">
                  <td className="px-4 py-3">
                    <p className="text-ink">{n.host}</p>
                    <p className="font-mono text-[12px] text-faint">{n.fingerprint.slice(0, 16)}…</p>
                  </td>
                  <td className={`px-4 py-3 ${n.online ? 'text-mint' : 'text-red-300'}`}>{n.online ? '● Online' : '○ Offline'}</td>
                  <td className="px-4 py-3 font-mono">{pct(n.uptime_24h)}</td>
                  <td className="px-4 py-3 font-mono">{pct(n.uptime_7d)}</td>
                  <td className="px-4 py-3 text-mute">{ago(n.last_check)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      <p className="mt-4 text-[13px] text-faint">Mycel checks every node every 10 minutes, the way the app connects to it.</p>
    </section>
  )
}

export default function Nodes() {
  useTitle('Mycel nodes')
  const q = new URLSearchParams(location.search)
  const bridge = q.get('bridge') ?? ''
  const fingerprint = (q.get('fingerprint') ?? '').toUpperCase()
  const wallet = (q.get('wallet') ?? '').toLowerCase()
  const registering = /^wss:\/\/[^/]+\/tor$/.test(bridge) && /^[0-9A-F]{40}$/.test(fingerprint) && isWallet(wallet)
  const [summary, setSummary] = useState<{ online: number; operators: number } | null>(null)

  useEffect(() => {
    fetch(`${API}/mycel/nodes/summary`)
      .then((r) => (r.ok ? r.json() : null))
      .then(setSummary)
      .catch(() => {})
  }, [])

  return (
    <>
      <PageHead label="Network · Nodes" title="Run a node. Make Mycel more anonymous for everyone.">
        <p>
          A Mycel node is a Tor bridge that the Mycel app can enter Tor through. Each independent node is one more
          door that nobody controls alone.{' '}
          <Link href="/learn/run-a-mycel-node" className="text-ink underline decoration-rule underline-offset-4">
            How it works
          </Link>
        </p>
        {summary && (
          <p className="mt-4 font-mono text-[14px] text-mint">
            ● {summary.online} node{summary.online === 1 ? '' : 's'} online · {summary.operators} operator
            {summary.operators === 1 ? '' : 's'}
          </p>
        )}
      </PageHead>

      {registering && <Register bridge={bridge} fingerprint={fingerprint} wallet={wallet} />}

      <section className="mx-auto mb-14 max-w-6xl px-6">
        <h2 className="text-2xl font-medium tracking-tight">Install</h2>
        <p className="mt-3 max-w-2xl text-[15px] text-mute">
          On a Linux server with Docker, a public IP address and ports 80 and 443 open. Replace the address with
          your wallet:
        </p>
        <div className="mt-5 flex items-center gap-3 rounded-xl border border-rule bg-deep/70 px-5 py-4">
          <code className="min-w-0 flex-1 overflow-x-auto whitespace-nowrap font-mono text-[13px] text-ink">{INSTALL}</code>
          <Copy text={INSTALL} />
        </div>
        <p className="mt-3 max-w-2xl text-[14px] text-faint">
          The script prints a link: open it here and sign with your wallet to register the node. Check on it any time
          with <code className="font-mono">~/mycel-node/mycel-node status</code>.
        </p>
      </section>

      <Dashboard initial={registering ? wallet : wallet && isWallet(wallet) ? wallet : ''} />
    </>
  )
}
