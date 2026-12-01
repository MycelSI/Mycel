// État partagé de l'application : session, comptes, soldes, données locales.
import { createContext, useCallback, useContext, useEffect, useRef, useState, type ReactNode } from 'react'
import { client, type Client } from './core'
import { emptyData, type LocalData } from './data'
import { accountsOf, clearSession, loadLocal, saveLocal, saveSession, type Accounts, type Session } from './session'

export type Balances = { chat: number; pay: number; freeNextAt: number }

type AppState = {
  session: Session
  accounts: Accounts
  chat: Client
  pay: Client
  data: LocalData
  update: (f: (d: LocalData) => LocalData) => void
  balances: Balances
  refreshBalances: () => Promise<void>
  setSession: (s: Session) => void
  logout: () => void
  toast: (text: string) => void
}

const Ctx = createContext<AppState | null>(null)

export function useApp(): AppState {
  const v = useContext(Ctx)
  if (!v) throw new Error('useApp hors de AppProvider')
  return v
}

export function AppProvider({
  session,
  onSession,
  children,
}: {
  session: Session
  onSession: (s: Session | null) => void
  children: ReactNode
}) {
  const [state, setState] = useState<{ accounts: Accounts; chat: Client; pay: Client } | null>(null)
  const [data, setData] = useState<LocalData | null>(null)
  const [balances, setBalances] = useState<Balances>({ chat: 0, pay: 0, freeNextAt: 0 })
  const [toastText, setToastText] = useState('')
  const saveTimer = useRef<number | undefined>(undefined)

  useEffect(() => {
    let alive = true
    ;(async () => {
      const accounts = await accountsOf(session)
      const [chat, pay] = await Promise.all([client(accounts.chat), client(accounts.pay)])
      const local = await loadLocal(session.secret, emptyData)
      if (!alive) return
      setState({ accounts, chat, pay })
      setData(local)
    })()
    return () => {
      alive = false
    }
  }, [session])

  const refreshBalances = useCallback(async () => {
    if (!state) return
    const read = async (c: Client) => {
      try {
        const u = await c.usage()
        return { balance: Number(u.balance_usd ?? 0), next: Number(u.free_next_at ?? 0) }
      } catch {
        return { balance: 0, next: 0 }
      }
    }
    const [c, p] = await Promise.all([read(state.chat), read(state.pay)])
    setBalances({ chat: c.balance, pay: p.balance, freeNextAt: c.next })
  }, [state])

  useEffect(() => {
    if (!state) return
    // Essai gratuit au premier passage (crée le compte de discussion), puis les soldes.
    state.chat
      .claimFree()
      .catch(() => {})
      .finally(() => refreshBalances())
    const t = setInterval(refreshBalances, 30_000)
    return () => clearInterval(t)
  }, [state, refreshBalances])

  const update = useCallback(
    (f: (d: LocalData) => LocalData) => {
      setData((d) => {
        const next = f(d ?? emptyData)
        window.clearTimeout(saveTimer.current)
        // Les conversations éphémères ne sont jamais enregistrées.
        const toSave = { ...next, conversations: next.conversations.filter((c) => !c.ephemeral) }
        saveTimer.current = window.setTimeout(() => saveLocal(session.secret, toSave), 400)
        return next
      })
    },
    [session.secret],
  )

  const toast = useCallback((text: string) => {
    setToastText(text)
    window.setTimeout(() => setToastText(''), 3500)
  }, [])

  if (!state || !data) {
    return (
      <div className="grid h-full place-items-center">
        <div className="flex items-center gap-3 text-mute">
          <span className="size-2 animate-pulse rounded-full bg-mint" /> Opening your account…
        </div>
      </div>
    )
  }

  return (
    <Ctx.Provider
      value={{
        session,
        accounts: state.accounts,
        chat: state.chat,
        pay: state.pay,
        data,
        update,
        balances,
        refreshBalances,
        setSession: (s) => {
          saveSession(s)
          onSession(s)
        },
        logout: () => {
          clearSession()
          onSession(null)
        },
        toast,
      }}
    >
      {children}
      {toastText && (
        <div className="fixed bottom-6 left-1/2 z-50 -translate-x-1/2 rounded-full border border-rule bg-deep px-5 py-2.5 text-[14px] text-ink shadow-2xl">
          {toastText}
        </div>
      )}
    </Ctx.Provider>
  )
}
