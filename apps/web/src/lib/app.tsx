// État partagé de l'application : session, comptes, soldes, données locales.
import { createContext, useCallback, useContext, useEffect, useRef, useState, type ReactNode } from 'react'
import { pullRefill } from './autorefill'
import { client, errorStatus, errorText, type Client } from './core'
import { resumeTransfers, transfer } from './credits'
import { emptyData, type LocalData } from './data'
import { usd } from './models'
import { accountsOf, clearSession, loadLocal, saveLocal, saveSession, type Accounts, type Session } from './session'

/** `known` : le solde a été lu au moins une fois (sinon il n'est pas « vide », il est inconnu). */
export type Balances = { chat: number; pay: number; freeNextAt: number; known: boolean }

type AppState = {
  session: Session
  accounts: Accounts
  chat: Client
  pay: Client
  data: LocalData
  update: (f: (d: LocalData) => LocalData) => void
  balances: Balances
  refreshBalances: () => Promise<void>
  /** Solde privé connu par une autre voie (la réponse d'un message). */
  setChatBalance: (usd: number) => void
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
  const [balances, setBalances] = useState<Balances>({ chat: 0, pay: 0, freeNextAt: 0, known: false })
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
    // Une lecture qui échoue (réseau, limite de requêtes, compte pas encore créé) garde la valeur
    // connue : le solde ne doit jamais s'afficher à zéro par erreur.
    const read = async (c: Client) => {
      try {
        const u = await c.usage()
        return { balance: Number(u.balance_usd ?? 0), next: Number(u.free_next_at ?? 0) }
      } catch {
        return null
      }
    }
    const [c, p] = await Promise.all([read(state.chat), read(state.pay)])
    setBalances((b) => ({
      chat: c?.balance ?? b.chat,
      pay: p?.balance ?? b.pay,
      freeNextAt: c?.next ?? b.freeNextAt,
      known: b.known || c !== null,
    }))
  }, [state])

  useEffect(() => {
    if (!state) return
    // Essai gratuit au premier passage (crée le compte de discussion), puis les soldes.
    state.chat
      .claimFree()
      .catch(() => {})
      .finally(() => refreshBalances())
    const t = setInterval(refreshBalances, 30_000)
    // Retour sur l'onglet : solde relu tout de suite (les minuteries ralentissent en arrière-plan).
    const onVisible = () => document.visibilityState === 'visible' && refreshBalances()
    document.addEventListener('visibilitychange', onVisible)
    return () => {
      clearInterval(t)
      document.removeEventListener('visibilitychange', onVisible)
    }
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

  // Recharges : suivi des dépôts en attente (quelle que soit la page), et recharge automatique
  // si l'utilisateur l'a activée. Les valeurs récentes passent par une référence, pour que la
  // boucle ne redémarre pas à chaque rendu.
  const latest = useRef({ data, balances })
  useEffect(() => {
    latest.current = { data, balances }
  })
  const looping = useRef(false)
  useEffect(() => {
    if (!state) return
    const loop = async () => {
      if (looping.current) return
      looping.current = true
      try {
        const { data: d, balances: b } = latest.current
        if (!d) return
        // Passages par crédits anonymes interrompus (réponse perdue, onglet fermé) : repris.
        if ((await resumeTransfers(session.secret).catch(() => 0)) > 0) {
          await refreshBalances()
          return
        }
        // Un dépôt crédité pendant ce tour : `d` et `b` sont périmés (délai de passage, soldes).
        // Le reste attend le tour suivant, lancé juste après avec les valeurs à jour.
        let credited = false
        for (const t of d.topups) {
          try {
            const s = await state.pay.depositStatus(t.invoice)
            if (s.status !== 'credited') {
              // Devis expiré sans paiement : retiré de la liste une heure après. Un paiement en
              // retard reste crédité par Mycel (le solde le montrera).
              const expiredFor = t.expires ? Date.now() / 1000 - t.expires : 0
              if (expiredFor > 3600 || Date.now() - t.created > 48 * 3600_000) {
                update((x) => ({ ...x, topups: x.topups.filter((y) => y.invoice !== t.invoice) }))
              }
              continue
            }
            update((x) => ({
              ...x,
              topups: x.topups.filter((y) => y.invoice !== t.invoice),
              lastCredit: { amount: t.credit, at: Date.now() },
              // Délai aléatoire de 5 à 30 min avant le passage au solde privé, si choisi.
              moveAfter:
                (x.settings.autoMove ?? 'instant') === 'delayed'
                  ? Date.now() + (5 + Math.random() * 25) * 60_000
                  : undefined,
            }))
            credited = true
            toast(`✓ ${usd(t.credit)} received.`)
            await refreshBalances()
          } catch (e) {
            if (errorStatus(e) === 404 || Date.now() - t.created > 48 * 3600_000) {
              update((x) => ({ ...x, topups: x.topups.filter((y) => y.invoice !== t.invoice) }))
            }
          }
        }
        if (credited) {
          // Passage au solde privé juste après, sans attendre le tour suivant.
          window.setTimeout(loop, 2500)
          return
        }
        // Passage automatique au solde privé (par défaut : tout de suite). Avec le délai
        // aléatoire, seulement des dollars entiers, pour que ni l'heure ni le montant ne relient
        // le dépôt au compte de discussion.
        const mode = d.settings.autoMove ?? 'instant'
        if (mode !== 'manual' && b.pay > 0 && Date.now() >= (d.moveAfter ?? 0)) {
          const pay = Number((await state.pay.usage().catch(() => ({ balance_usd: 0 }))).balance_usd ?? 0)
          const cents = mode === 'delayed' ? Math.floor(pay) * 100 : Math.floor(pay * 100)
          if (cents >= 1) {
            await transfer(session.secret, state.accounts.pay, state.accounts.chat, cents)
            update((x) => ({ ...x, lastCredit: undefined, moveAfter: undefined }))
            toast(`✓ ${usd(cents / 100)} added to your balance.`)
            await refreshBalances()
            return
          }
        }
        const r = d.settings.refill
        // Solde inconnu (pas encore lu, ou Tor coupé) : jamais de prélèvement à l'aveugle.
        if (r.mode !== 'auto' || !r.wallet || !b.known || b.chat >= r.below) return
        const waiting = d.topups.some((t) => t.auto)
        if (waiting || Date.now() - (r.lastPullAt ?? 0) < 3600_000) return
        update((x) => ({ ...x, settings: { ...x.settings, refill: { ...x.settings.refill, lastPullAt: Date.now() } } }))
        try {
          const q = await pullRefill(state.accounts.pay, r.wallet, r.amount)
          update((x) => ({
            ...x,
            topups: [...x.topups, { invoice: q.invoice, credit: q.credit_usd, method: 'ethereum:usdc', created: Date.now(), auto: true }],
          }))
          toast(`Auto-refill: ${usd(q.credit_usd)} requested from your wallet.`)
        } catch (e) {
          toast(`Auto-refill failed: ${errorText(e)}`)
        }
      } catch {
        /* nouvel essai au prochain tour */
      } finally {
        looping.current = false
      }
    }
    loop()
    const t = setInterval(loop, 30_000)
    return () => clearInterval(t)
  }, [state, session.secret, update, toast, refreshBalances])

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
        setChatBalance: (usd) => setBalances((b) => ({ ...b, chat: usd, known: true })),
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
