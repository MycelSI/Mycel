import { useEffect, useState } from 'react'
import { AppProvider, useApp } from './lib/app'
import { usd, usdBalance } from './lib/models'
import { loadSession, type Session } from './lib/session'
import { ThemeToggle } from './lib/theme'
import { setUi, useUi } from './lib/ui'
import { Link, usePath } from './router'
import NetworkGate from './components/NetworkGate'
import Tutorial from './components/Tutorial'
import Billing from './pages/Billing'
import Chat from './pages/Chat'
import Connect from './pages/Connect'
import Keys from './pages/Keys'
import Mining from './pages/Mining'
import ModelsPage from './pages/Models'
import Settings from './pages/Settings'
import Usage from './pages/Usage'

type NavItem = { href: string; label: string; icon: string }

// Sous Settings, à part : les nœuds (Mining) n'ont rien à voir avec le compte de discussion.
const miningNav: NavItem = { href: '/mining', label: 'Mining', icon: 'M12 3v4M12 17v4M3 12h4M17 12h4M6 6l2.5 2.5M15.5 15.5L18 18M6 18l2.5-2.5M15.5 8.5L18 6M12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6z' }


// Icônes au trait (24×24), dessinées ici : aucune ressource externe.
const nav: NavItem[] = [
  { href: '/', label: 'Chat', icon: 'M4 5h16v11H8l-4 4z' },
  { href: '/usage', label: 'Usage', icon: 'M4 20V10M10 20V4M16 20v-7M22 20H2' },
  { href: '/billing', label: 'Billing', icon: 'M3 6h18v12H3zM3 10h18M7 15h4' },
  { href: '/keys', label: 'API keys', icon: 'M14 10a4 4 0 1 1-1.2-2.8L21 15v3h-3v-2h-2v-2' },
  { href: '/models', label: 'Models', icon: 'M12 3l8 4.5v9L12 21l-8-4.5v-9zM12 12l8-4.5M12 12v9M12 12L4 7.5' },
  { href: '/settings', label: 'Settings', icon: 'M12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6zM19.4 15a1.6 1.6 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.6 1.6 0 0 0-2.7 1.1V21a2 2 0 1 1-4 0v-.1A1.6 1.6 0 0 0 7.5 19.4l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1A1.6 1.6 0 0 0 3.6 14H3a2 2 0 1 1 0-4h.1A1.6 1.6 0 0 0 4.6 7.5l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1A1.6 1.6 0 0 0 10 3.6V3a2 2 0 1 1 4 0v.1a1.6 1.6 0 0 0 2.6 1.1l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1A1.6 1.6 0 0 0 20.4 10H21a2 2 0 1 1 0 4h-.1a1.6 1.6 0 0 0-1.5 1z' },
]

export function Icon({ d, size = 18 }: { d: string; size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d={d} />
    </svg>
  )
}

function Sidebar() {
  const path = usePath()
  const { balances, session } = useApp()
  const { navCollapsed } = useUi()
  const active = (href: string) => (href === '/' ? path === '/' || path.startsWith('/c/') : path.startsWith(href))
  // Repliée : icônes seules. Sur un petit écran, toujours repliée.
  const full = navCollapsed ? 'hidden' : 'hidden lg:inline'
  const fullBlock = navCollapsed ? 'hidden' : 'hidden lg:block'
  return (
    <aside
      className={`flex h-full w-[68px] shrink-0 flex-col border-r border-rule bg-night transition-[width] duration-200 ${navCollapsed ? '' : 'lg:w-[220px]'}`}
    >
      <div className="flex h-16 items-center px-5">
        <Link href="/" className="flex items-center gap-2.5">
          <img src="/logo.png" alt="Mycel" className="size-[24px]" />
          <span className={`${full} text-[17px] font-medium tracking-tight`}>Mycel</span>
        </Link>
      </div>
      <nav className="mt-2 flex flex-1 flex-col gap-0.5 px-2.5">
        {nav.map((n) => (
          <Link
            key={n.href}
            href={n.href}
            title={n.label}
            className={`flex items-center gap-3 rounded-lg px-3 py-2.5 text-[14px] transition ${
              active(n.href) ? 'bg-slate-dim text-ink' : 'text-mute hover:bg-deep hover:text-ink'
            }`}
          >
            <Icon d={n.icon} />
            <span className={full}>{n.label}</span>
          </Link>
        ))}
        <div className="mx-3 my-2 border-t border-rule" />
        <Link
          href={miningNav.href}
          title={miningNav.label}
          className={`flex items-center gap-3 rounded-lg px-3 py-2.5 text-[14px] transition ${
            active(miningNav.href) ? 'bg-slate-dim text-ink' : 'text-mute hover:bg-deep hover:text-ink'
          }`}
        >
          <Icon d={miningNav.icon} />
          <span className={full}>{miningNav.label}</span>
        </Link>
      </nav>
      <div className="px-2.5">
        <ThemeToggle compact={navCollapsed} />
        <button
          type="button"
          onClick={() => setUi((u) => ({ navCollapsed: !u.navCollapsed }))}
          title={navCollapsed ? 'Expand the sidebar' : 'Collapse the sidebar'}
          className="mt-0.5 hidden w-full items-center gap-3 rounded-lg px-3 py-2.5 text-[14px] text-mute transition hover:bg-deep hover:text-ink lg:flex"
        >
          <Icon d={navCollapsed ? 'M4 4h16v16H4zM9 4v16M13 9l3 3-3 3' : 'M4 4h16v16H4zM9 4v16M16 9l-3 3 3 3'} />
          <span className={full}>Collapse</span>
        </button>
      </div>
      <Link href="/billing" className="m-2.5 rounded-lg border border-rule p-3 transition hover:border-slate" title={`Balance ${usdBalance(balances.chat)}`}>
        <span className={`${fullBlock} text-[11px] uppercase tracking-[0.14em] text-faint`}>Balance</span>
        <span className={`block font-mono text-[12px] text-ink ${navCollapsed ? '' : 'lg:mt-1 lg:text-[16px]'}`}>
          {!balances.known ? '…' : navCollapsed ? usd(balances.chat) : usdBalance(balances.chat)}
        </span>
        {balances.pay > 0 && <span className={`mt-0.5 ${fullBlock} text-[12px] text-mint`}>+{usd(balances.pay)} arriving</span>}
        <span className={`mt-1 ${fullBlock} truncate text-[12px] text-faint`}>
          {session.kind === 'wallet' ? `${session.walletName ?? 'Wallet'} · ${session.address?.slice(0, 6)}…${session.address?.slice(-4)}` : 'Recovery phrase'}
        </span>
      </Link>
    </aside>
  )
}

function Tour() {
  const { data } = useApp()
  return data.tutorialDone ? null : <Tutorial />
}

function Page() {
  const path = usePath()
  if (path === '/' || path.startsWith('/c/')) return <Chat />
  if (path.startsWith('/usage')) return <Usage />
  if (path.startsWith('/billing')) return <Billing />
  if (path.startsWith('/keys')) return <Keys />
  if (path.startsWith('/models')) return <ModelsPage />
  if (path.startsWith('/mining')) return <Mining />
  if (path.startsWith('/settings')) return <Settings />
  return <Chat />
}

export default function App() {
  const [session, setSession] = useState<Session | null>(loadSession)
  // Dès l'ouverture : les moteurs se téléchargent pendant que l'utilisateur se connecte.
  useEffect(() => {
    import('./lib/tor').then((m) => m.preloadTor())
  }, [])
  if (!session) return <Connect onSession={setSession} />
  // Rien ne part vers Mycel avant que Tor soit prêt (ou que l'utilisateur ait choisi de s'en
  // passer pour cet onglet).
  return (
    <NetworkGate>
      <AppProvider session={session} onSession={setSession}>
        <div className="flex h-full overflow-hidden">
          <Sidebar />
          <main className="min-w-0 flex-1 overflow-hidden">
            <Page />
          </main>
        </div>
        <Tour />
      </AppProvider>
    </NetworkGate>
  )
}
