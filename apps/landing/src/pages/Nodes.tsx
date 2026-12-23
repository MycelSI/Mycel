// Nœuds Mycel : comment ça marche. L'installation, l'enregistrement et le suivi sont dans
// l'onglet Mining de l'application.
import { PageHead } from '../components/parts'
import { APP_URL } from '../components/Nav'
import { Link, useTitle } from '../router'

const steps: [title: string, text: string][] = [
  [
    'Download and open',
    'One program for Windows, macOS or Linux. Opened, it shows a control panel in your browser: connect your wallet — no account, no email — and start the node.',
  ],
  [
    'It sets itself up',
    'It opens port 443 on your router by itself (UPnP), gets its own HTTPS certificate, and registers as a service so it starts again every time the computer restarts.',
  ],
  [
    'Link it to your wallet',
    'It shows a link to the Mining tab of the app. Your wallet signs a short message — no transaction, no fee — and Mycel checks that the node works.',
  ],
  [
    'Follow it in the app',
    'The Mining tab shows each node’s status, uptime, connections and traffic relayed, for as many wallets as you like.',
  ],
]

const facts: [title: string, text: string][] = [
  [
    'What a node does',
    'People using the Mycel app enter the Tor network through it. The node passes encrypted bytes to a Tor relay chosen by the user’s browser. It never sees a message, never runs the AI, and cannot read what goes through it.',
  ],
  [
    'What a node sees',
    'Like the first relay of any Tor connection, it sees the IP address of the people who connect through it — never what they send, nor where it goes.',
  ],
  [
    'Why it matters',
    'Until there are enough nodes, the app enters Tor through a public bridge run by the Tor Project. Every independent node is one more door that nobody controls alone: the network becomes decentralized and harder to watch or block.',
  ],
  [
    'Stopping it',
    'Closing the status window does not stop the node. Only “mycel-node stop” does: it closes the router port and the node stays off, even after a restart, until you start it again.',
  ],
  [
    'What it needs',
    'A computer that stays on and an Internet connection — any router. When people can reach the node directly it uses that; otherwise (4G/5G box, two routers, VPN) it switches to WebRTC mode: Mycel introduces each user to your node, then they connect directly.',
  ],
  [
    'Rewards',
    '25% of Mycel’s margin on every paid answer goes to a miners pool. Every Monday the week’s pool is shared by score: checks passed (one share per IP address) with a capped bonus for traffic. Earnings are paid to the operator’s wallet in the Mycel token, bought with that USDC; the token’s own fees are shared by the same weekly shares. The token is MYCEL on Robinhood Chain, contract 0x849f7c6c02418c92e28f02b068ddd4989c4e53b9. Earnings are shown in the Mining tab.',
  ],
]

export default function Nodes() {
  useTitle('Mycel nodes')
  return (
    <>
      <PageHead label="Network · Nodes" title="Run a node. Make Mycel more anonymous for everyone.">
        <p>
          A Mycel node is a small program that turns your computer into a door into the Tor network for Mycel users.
          Everything — install, registration, monitoring — happens in the Mining tab of the app.
        </p>
        <div className="mt-6 flex flex-wrap items-center gap-4">
          <a href={`${APP_URL}/mining`} className="rounded-full bg-ink px-6 py-3 text-[15px] font-medium text-night transition hover:bg-glow">
            Open Mining in the app
          </a>
          <Link href="/learn/run-a-mycel-node" className="text-[14px] text-mute underline decoration-faint underline-offset-4 hover:text-ink">
            The full explanation
          </Link>
        </div>
      </PageHead>

      <section className="mx-auto max-w-6xl px-6">
        <h2 className="text-2xl font-medium tracking-tight">How it works</h2>
        <ol className="mt-6 grid gap-px overflow-hidden rounded-xl border border-rule bg-rule sm:grid-cols-2">
          {steps.map(([title, text], i) => (
            <li key={title} className="bg-night p-6">
              <span className="font-mono text-[13px] text-mint">{String(i + 1).padStart(2, '0')}</span>
              <p className="mt-2 text-[16px] text-ink">{title}</p>
              <p className="mt-1.5 text-[15px] leading-relaxed text-mute">{text}</p>
            </li>
          ))}
        </ol>
      </section>

      <section className="mx-auto mt-14 max-w-6xl px-6">
        <div className="overflow-hidden rounded-xl border border-rule">
          {facts.map(([title, text]) => (
            <div key={title} className="grid gap-2 border-b border-rule/70 px-5 py-5 last:border-0 sm:grid-cols-[200px_1fr]">
              <p className="text-[15px] text-ink">{title}</p>
              <p className="text-[15px] leading-relaxed text-mute">{text}</p>
            </div>
          ))}
        </div>
      </section>
    </>
  )
}
