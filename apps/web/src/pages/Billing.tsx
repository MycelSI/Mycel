import QRCode from 'qrcode'
import { useEffect, useState } from 'react'
import { useApp } from '../lib/app'
import { disableAutoRefill, enableAutoRefill } from '../lib/autorefill'
import { API_URL, errorStatus, errorText } from '../lib/core'
import { redeemTokens, transfer } from '../lib/credits'
import { spentToday, type Settings } from '../lib/data'
import { usd } from '../lib/models'
import { erc20TransferData, sendTransaction } from '../lib/wallet'
import { activeAccount, findWallet, switchChain } from '../lib/wallet-find'

type Method = {
  method: string
  symbol: string
  chain_id?: number
  token?: string
  via?: string
  max_swap_fee_share?: number
}
type Info = { methods: Method[]; min_credit_usd: number; max_credit_usd: number; autorefill?: string | null }

type Quote = {
  invoice: string
  method: string
  chain_id: number
  token: string
  symbol: string
  address: string
  send_units: string
  send_amount: string
  credit_usd: number
  total_fee_usd: number
  expires_at: number
  confirmations: number
  pay_with?: {
    provider: string
    deposit_address: string
    deposit_memo: string | null
    amount: string
    swap_fee_usd: number | null
    pay_before: number
  }
}

const methodLabels: Record<string, string> = {
  'ethereum:usdc': 'USDC · Ethereum',
  'robinhood:usdg': 'USDG · Robinhood Chain',
  'zcash:zec': 'Zcash (ZEC)',
  'monero:xmr': 'Monero (XMR)',
}

/** Montants ronds : un montant exact relierait le retrait au dépôt. */
const ROUND = [5, 10, 20, 50, 100, 200, 500]

function Countdown({ until }: { until: number }) {
  const [now, setNow] = useState(Date.now() / 1000)
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now() / 1000), 1000)
    return () => clearInterval(t)
  }, [])
  const left = Math.max(0, Math.floor(until - now))
  if (left === 0) return <span className="text-red-300">expired</span>
  return (
    <span className="font-mono">
      {Math.floor(left / 60)}:{String(left % 60).padStart(2, '0')}
    </span>
  )
}

function Copy({ text }: { text: string }) {
  const [done, setDone] = useState(false)
  return (
    <button
      type="button"
      className="shrink-0 text-[12px] text-faint transition hover:text-ink"
      onClick={() => {
        navigator.clipboard.writeText(text)
        setDone(true)
        setTimeout(() => setDone(false), 1500)
      }}
    >
      {done ? 'Copied' : 'Copy'}
    </button>
  )
}

function QuoteCard({ q, onClose }: { q: Quote; onClose: () => void }) {
  const { session, toast } = useApp()
  const swap = q.pay_with
  const address = swap?.deposit_address ?? q.address
  const amount = swap?.amount ?? q.send_amount
  const symbol = swap ? (q.method === 'zcash:zec' ? 'ZEC' : 'XMR') : q.symbol
  const deadline = swap?.pay_before ?? q.expires_at
  const [qr, setQr] = useState('')
  const [paying, setPaying] = useState(false)

  useEffect(() => {
    QRCode.toDataURL(address, { margin: 1, width: 200, color: { dark: '#05080c', light: '#eef2f1' } }).then(setQr)
  }, [address])

  const payWithWallet = async () => {
    setPaying(true)
    try {
      const w = await findWallet(session.walletName)
      if (!w) throw new Error('Wallet not found in this browser. Is the extension unlocked?')
      // Le compte actif du wallet paie (la recharge peut venir de n'importe quel compte).
      const from = await activeAccount(w)
      await switchChain(w, q.chain_id)
      await sendTransaction(w.provider, {
        from,
        to: q.token,
        data: erc20TransferData(q.address, BigInt(q.send_units)),
      })
      toast('Payment sent. It is credited after confirmation.')
    } catch (e) {
      toast(errorText(e))
    } finally {
      setPaying(false)
    }
  }

  return (
    <div className="card mt-6 p-6">
      <div className="flex items-start justify-between gap-4">
        <div>
          <p className="label">Send exactly</p>
          <p className="mt-2 font-mono text-2xl text-ink">
            {amount} {symbol}
          </p>
          <p className="mt-1 text-[13px] text-faint">
            For {usd(q.credit_usd)} of credit · fees {usd(q.total_fee_usd + (swap?.swap_fee_usd ?? 0))} · expires in{' '}
            <Countdown until={deadline} />
          </p>
        </div>
        <button type="button" className="text-[13px] text-faint hover:text-ink" onClick={onClose}>
          Close
        </button>
      </div>
      <div className="mt-6 flex flex-wrap items-start gap-6">
        {qr && <img src={qr} alt="Deposit address" className="size-[150px] rounded-lg" />}
        <div className="min-w-0 flex-1 space-y-3 text-[14px]">
          <div>
            <p className="label">One-time address{swap ? ` (${swap.provider})` : ''}</p>
            <div className="mt-1.5 flex items-center gap-3 rounded-lg border border-rule bg-night px-3 py-2">
              <span className="min-w-0 flex-1 break-all font-mono text-[13px] text-ink">{address}</span>
              <Copy text={address} />
            </div>
          </div>
          {swap?.deposit_memo && (
            <div>
              <p className="label">Memo (required)</p>
              <div className="mt-1.5 flex items-center gap-3 rounded-lg border border-rule bg-night px-3 py-2">
                <span className="flex-1 font-mono text-[13px] text-ink">{swap.deposit_memo}</span>
                <Copy text={swap.deposit_memo} />
              </div>
            </div>
          )}
          <p className="text-[13px] leading-relaxed text-faint">
            <strong className="font-medium text-ink">Single use: never send to this address again.</strong>{' '}
            For your next top-up, get a new address here; a payment sent to it after it expires is
            not credited to your account. Send the exact amount in one transaction;
            {swap
              ? ` ${swap.provider} converts it to USDC and pays Mycel. Mycel never sees your ${symbol} address.`
              : ` it is credited after ${q.confirmations} confirmations.`}
          </p>
          {!swap && session.kind === 'wallet' && (
            <button type="button" className="btn" disabled={paying} onClick={payWithWallet}>
              {paying ? 'Confirm in your wallet…' : `Pay with ${session.walletName ?? 'wallet'}`}
            </button>
          )}
        </div>
      </div>
    </div>
  )
}

export default function Billing() {
  const app = useApp()
  const { data, update, pay, chat, accounts, balances, refreshBalances, toast, session } = app
  const [info, setInfo] = useState<Info | null>(null)
  const [method, setMethod] = useState(data.settings.refill.method)
  const [amount, setAmount] = useState(String(data.settings.refill.amount))
  const [refund, setRefund] = useState('')
  const [quote, setQuote] = useState<Quote | null>(null)
  const [busy, setBusy] = useState('')
  const [error, setError] = useState('')

  useEffect(() => {
    fetch(`${API_URL}/mycel/deposit/info`)
      .then((r) => (r.ok ? r.json() : Promise.reject()))
      .then(setInfo)
      .catch(() => setInfo({ methods: [], min_credit_usd: 5, max_credit_usd: 1000 }))
  }, [])

  // Le suivi des recharges en attente tourne dans AppProvider, sur toutes les pages.

  // Jetons retirés mais pas déposés (coupure) : on les dépose, un par un pour écarter ceux
  // déjà dépensés.
  useEffect(() => {
    if (data.pendingTokens.length === 0) return
    ;(async () => {
      for (const t of data.pendingTokens) {
        try {
          await redeemTokens(chat, accounts.chat, [t])
        } catch (e) {
          if (errorStatus(e) !== 409) continue
        }
        update((d) => ({ ...d, pendingTokens: d.pendingTokens.filter((x) => JSON.stringify(x) !== JSON.stringify(t)) }))
      }
      refreshBalances()
    })()
    // Une seule reprise par ouverture de la page.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  const selected = info?.methods.find((m) => m.method === method)
  const needsRefund = method === 'zcash:zec'

  const getQuote = async () => {
    setError('')
    setBusy('quote')
    try {
      // Une adresse encore valable pour le même moyen et le même montant : on la réaffiche au
      // lieu d'en créer une autre (deux devis pour un seul paiement prêtaient à confusion).
      const now = Date.now() / 1000
      const same = data.topups.find(
        (t) => t.method === method && t.credit === Number(amount) && t.quote && (t.expires ?? 0) - now > 120,
      )
      if (same) {
        setQuote(same.quote as Quote)
        return
      }
      const q: Quote = await pay.depositQuote(method, Number(amount), needsRefund ? refund.trim() : null)
      setQuote(q)
      update((d) => ({
        ...d,
        topups: [
          ...d.topups,
          { invoice: q.invoice, credit: q.credit_usd, method, created: Date.now(), expires: q.pay_with?.pay_before ?? q.expires_at, quote: q },
        ],
        settings: { ...d.settings, refill: { ...d.settings.refill, method } },
      }))
    } catch (e) {
      setError(errorText(e))
    } finally {
      setBusy('')
    }
  }

  const move = async (dollars: number) => {
    setBusy('move')
    try {
      await transfer(session.secret, accounts.pay, accounts.chat, dollars * 100)
      update((d) => ({ ...d, lastCredit: undefined }))
      toast(`${usd(dollars)} moved to your private balance.`)
    } catch (e) {
      toast(`Not moved: ${errorText(e)}`)
    } finally {
      setBusy('')
      refreshBalances()
    }
  }

  const setSettings = (f: (s: Settings) => Settings) => update((d) => ({ ...d, settings: f(d.settings) }))
  const refill = data.settings.refill
  const autoAvailable = !!info?.autorefill && session.kind === 'wallet' && !!session.address
  const [autoSetup, setAutoSetup] = useState(false)
  const [autoStep, setAutoStep] = useState('')

  const turnOnAuto = async () => {
    setBusy('auto')
    setAutoStep('')
    try {
      const w = await findWallet(session.walletName)
      if (!w) throw new Error('Wallet not found in this browser. Is the extension unlocked?')
      const wallet = await enableAutoRefill(w, accounts.pay, refill.amount, refill.maxPerDay ?? refill.amount * 2, setAutoStep)
      setSettings((s) => ({ ...s, refill: { ...s.refill, mode: 'auto', wallet, lastPullAt: 0 } }))
      setAutoSetup(false)
      toast('Automatic refill is on.')
    } catch (e) {
      toast(errorText(e))
    } finally {
      setBusy('')
      setAutoStep('')
    }
  }

  const turnOffAuto = async () => {
    setBusy('auto')
    try {
      const w = await findWallet(session.walletName)
      const wallet = refill.wallet ?? session.address
      if (w && wallet) await disableAutoRefill(w, wallet, accounts.pay, setAutoStep)
      setSettings((s) => ({ ...s, refill: { ...s.refill, mode: 'reminder', wallet: undefined } }))
      toast('Automatic refill is off.')
    } catch (e) {
      toast(errorText(e))
    } finally {
      setBusy('')
      setAutoStep('')
    }
  }
  const reminder = refill.mode === 'reminder' && balances.known && balances.chat < refill.below
  const movable = ROUND.filter((n) => n <= balances.pay)
  const moveMode = data.settings.autoMove ?? 'instant'

  return (
    <div className="scroll-thin h-full overflow-y-auto">
      <div className="mx-auto max-w-[900px] px-6 py-10">
        <p className="label">Billing</p>
        <h1 className="mt-3 text-3xl font-medium tracking-tight">Prepaid, no card, no name.</h1>

        {data.lastCredit && (
          <div className="mt-6 flex flex-wrap items-center gap-4 rounded-xl border border-mint/40 bg-mint/10 px-5 py-4">
            <span className="grid size-9 place-items-center rounded-full bg-mint/20 text-[18px] text-mint">✓</span>
            <span className="min-w-[200px] flex-1">
              <span className="block text-[15px] text-ink">{usd(data.lastCredit.amount)} received</span>
              <span className="block text-[13px] text-mute">
                {moveMode === 'instant'
                  ? 'Adding it to your balance…'
                  : moveMode === 'delayed'
                    ? 'It joins your balance within 30 minutes (random delay, for privacy).'
                    : 'It is on your funding balance. Move it to your balance to chat with it.'}
              </span>
            </span>
            {moveMode === 'manual' && movable.length > 0 && (
              <button type="button" className="btn" disabled={!!busy} onClick={() => move(movable[movable.length - 1])}>
                {busy === 'move' ? 'Moving…' : `Move ${usd(movable[movable.length - 1])} to private`}
              </button>
            )}
            <button type="button" className="text-[13px] text-faint hover:text-ink" onClick={() => update((d) => ({ ...d, lastCredit: undefined }))}>
              Dismiss
            </button>
          </div>
        )}

        {reminder && (
          <div className="mt-6 rounded-xl border border-slate/60 bg-slate-dim/30 px-4 py-3 text-[14px] text-mute">
            Your balance is below {usd(refill.below)}. Top up {usd(refill.amount)} below to keep going.
          </div>
        )}

        <div className="mt-8 grid gap-px overflow-hidden rounded-xl border border-rule bg-rule sm:grid-cols-3">
          <div className="bg-night p-5">
            <p className="label">Balance</p>
            <p className="mt-2 font-mono text-2xl text-ink">{balances.known ? usd(balances.chat) : '…'}</p>
            <p className="mt-1 text-[12px] text-faint">What your chats and API keys spend.</p>
          </div>
          <div className="bg-night p-5">
            <p className="label">Funding balance</p>
            <p className="mt-2 font-mono text-2xl text-ink">{usd(balances.pay)}</p>
            <p className="mt-1 text-[12px] text-faint">Deposits land here, then move to your balance.</p>
          </div>
          <div className="bg-night p-5">
            <p className="label">Spent today</p>
            <p className="mt-2 font-mono text-2xl text-ink">{usd(spentToday(data.usage))}</p>
            <p className="mt-1 text-[12px] text-faint">{data.settings.dailyCap ? `Cap ${usd(data.settings.dailyCap)}` : 'No daily cap'}</p>
          </div>
        </div>

        <h2 className="mt-12 text-lg font-medium">Top up</h2>
        <p className="mt-2 text-[14px] leading-relaxed text-mute">
          Pay in crypto, no account details needed. The amount is added to your balance once the
          payment confirms (see “From deposit to balance” below).
        </p>
        <div className="card mt-5 p-5">
          <div className="grid gap-2 sm:grid-cols-2">
            {(info?.methods ?? []).map((m) => (
              <button
                key={m.method}
                type="button"
                onClick={() => setMethod(m.method)}
                className={`rounded-lg border px-4 py-3 text-left transition ${method === m.method ? 'border-slate bg-slate-dim/40' : 'border-rule hover:border-slate'}`}
              >
                <span className="block text-[14px] text-ink">{methodLabels[m.method] ?? m.symbol}</span>
                <span className="block text-[12px] text-faint">
                  {m.via ? `Swapped to USDC · fees capped at ${Math.round((m.max_swap_fee_share ?? 0.05) * 100)}%` : 'Direct, about 1–2% conversion fees'}
                </span>
              </button>
            ))}
            {info && info.methods.length === 0 && <p className="text-[14px] text-faint">Deposits are unavailable right now.</p>}
          </div>
          <div className="mt-5 flex flex-wrap items-end gap-3">
            <label className="w-40">
              <span className="label">Credit (USD)</span>
              <input
                type="number"
                min={info?.min_credit_usd ?? 5}
                max={info?.max_credit_usd ?? 1000}
                value={amount}
                onChange={(e) => setAmount(e.target.value)}
                className="field mt-1.5 font-mono"
              />
            </label>
            {needsRefund && (
              <label className="min-w-[260px] flex-1">
                <span className="label">Your ZEC refund address</span>
                <input value={refund} onChange={(e) => setRefund(e.target.value)} className="field mt-1.5 font-mono" placeholder="t1… or u1…" spellCheck={false} />
              </label>
            )}
            <button type="button" className="btn" disabled={!selected || !!busy || (needsRefund && !refund.trim())} onClick={getQuote}>
              {busy === 'quote' ? 'Preparing…' : 'Get deposit address'}
            </button>
          </div>
          <p className="mt-3 text-[12px] text-faint">
            Between {usd(info?.min_credit_usd ?? 5)} and {usd(info?.max_credit_usd ?? 1000)} per deposit.
            {method === 'monero:xmr' && ' Monero swaps cost about $2.50 + 1.5%, so they only go through from about $75.'}
          </p>
          {error && <p className="mt-4 rounded-lg border border-red-400/30 bg-red-400/5 px-4 py-3 text-[14px] text-red-300">{error}</p>}
        </div>

        {quote && <QuoteCard q={quote} onClose={() => setQuote(null)} />}

        {data.topups.length > 0 && (
          <div className="mt-4 text-[13px] text-faint">
            {data.topups.map((t) => (
              <p key={t.invoice} className="flex flex-wrap items-center gap-2 py-0.5">
                {t.expires && t.expires < Date.now() / 1000 ? (
                  <>
                    <span className="size-1.5 rounded-full bg-faint" />
                    {usd(t.credit)} by {methodLabels[t.method] ?? t.method}: address expired, nothing received yet (a late payment is still credited)
                  </>
                ) : (
                  <>
                    <span className="size-1.5 animate-pulse rounded-full bg-mint" />
                    Waiting for {usd(t.credit)} by {methodLabels[t.method] ?? t.method}
                    {t.expires ? (
                      <>
                        {' '}· expires in <Countdown until={t.expires} />
                      </>
                    ) : (
                      ` (since ${new Date(t.created).toLocaleString()})`
                    )}
                    {!!t.quote && (
                      <button type="button" className="ml-1 hover:text-ink" onClick={() => setQuote(t.quote as Quote)}>
                        Show address
                      </button>
                    )}
                  </>
                )}
                <button
                  type="button"
                  className="ml-2 hover:text-ink"
                  onClick={() => update((d) => ({ ...d, topups: d.topups.filter((x) => x.invoice !== t.invoice) }))}
                >
                  Forget
                </button>
              </p>
            ))}
          </div>
        )}

        <h2 className="mt-12 text-lg font-medium">From deposit to balance</h2>
        <p className="mt-2 max-w-2xl text-[14px] leading-relaxed text-mute">
          Deposits land on a funding account, then move to the balance your chats use through
          anonymous credits made on this device. Mycel sees money arrive and money being spent, but
          cannot tell they belong to the same person.
        </p>
        <div className="mt-4 grid gap-2 sm:grid-cols-3">
          {(
            [
              ['instant', 'Instantly', 'Ready to use as soon as the deposit confirms. Recommended.'],
              ['delayed', 'After a random delay', '5 to 30 minutes, whole dollars only. Harder to link timing and amount.'],
              ['manual', 'Manually', 'You choose when and how much to move.'],
            ] as const
          ).map(([k, label, hint]) => (
            <button
              key={k}
              type="button"
              onClick={() => setSettings((s) => ({ ...s, autoMove: k }))}
              className={`rounded-lg border px-4 py-3 text-left transition ${moveMode === k ? 'border-slate bg-slate-dim/40' : 'border-rule hover:border-slate'}`}
            >
              <span className="block text-[14px] text-ink">{label}</span>
              <span className="block text-[12px] text-faint">{hint}</span>
            </button>
          ))}
        </div>
        {(moveMode === 'manual' || balances.pay >= 5) && (
          <div className="mt-4 flex flex-wrap items-center gap-2">
            <span className="mr-2 text-[13px] text-faint">Funding balance {usd(balances.pay)}</span>
            {movable.map((n) => (
              <button key={n} type="button" className="btn-ghost" disabled={!!busy} onClick={() => move(n)}>
                {busy === 'move' ? 'Moving…' : `Move ${usd(n)}`}
              </button>
            ))}
            {movable.length === 0 && <span className="text-[13px] text-faint">Nothing to move yet (under $5).</span>}
          </div>
        )}

        <h2 className="mt-12 text-lg font-medium">Limits and refills</h2>
        <div className="card mt-4 divide-y divide-rule/70">
          <label className="flex flex-wrap items-center gap-4 p-5">
            <span className="flex-1">
              <span className="block text-[14px] text-ink">Daily spending cap</span>
              <span className="block text-[12px] text-faint">The app stops sending once you reach it. 0 means no cap.</span>
            </span>
            <input
              type="number"
              min={0}
              step={0.5}
              value={data.settings.dailyCap}
              onChange={(e) => setSettings((s) => ({ ...s, dailyCap: Math.max(0, Number(e.target.value) || 0) }))}
              className="field w-28 font-mono"
            />
          </label>
          <div className="p-5">
            <span className="block text-[14px] text-ink">When the balance runs low</span>
            <div className="mt-3 flex flex-wrap gap-2">
              {(
                [
                  ['off', 'Do nothing'],
                  ['reminder', 'Remind me'],
                  ['auto', autoAvailable ? 'Refill automatically' : 'Refill automatically (wallet only)'],
                ] as const
              ).map(([k, label]) => (
                <button
                  key={k}
                  type="button"
                  disabled={!!busy || (k === 'auto' && !autoAvailable && refill.mode !== 'auto')}
                  onClick={() => {
                    if (k === 'auto') {
                      if (refill.mode !== 'auto') setAutoSetup(true)
                      return
                    }
                    if (refill.mode === 'auto') {
                      if (confirm('Turn off automatic refill? Your wallet will ask you to remove the rule and the allowance.')) turnOffAuto()
                      return
                    }
                    setSettings((s) => ({ ...s, refill: { ...s.refill, mode: k } }))
                  }}
                  className={`rounded-full border px-4 py-1.5 text-[13px] transition disabled:cursor-not-allowed disabled:opacity-40 ${refill.mode === k || (k === 'auto' && autoSetup) ? 'border-slate bg-slate-dim text-ink' : 'border-rule text-mute hover:text-ink'}`}
                >
                  {label}
                </button>
              ))}
            </div>
            {refill.mode !== 'off' && (
              <div className="mt-4 flex flex-wrap gap-4 text-[13px] text-mute">
                <label className="flex items-center gap-2">
                  When below
                  <input type="number" min={0} step={0.5} value={refill.below} onChange={(e) => setSettings((s) => ({ ...s, refill: { ...s.refill, below: Math.max(0, Number(e.target.value) || 0) } }))} className="field w-24 font-mono" />
                </label>
                <label className="flex items-center gap-2">
                  {refill.mode === 'auto' || autoSetup ? 'refill' : 'suggest'}
                  <input
                    type="number"
                    min={5}
                    step={5}
                    disabled={refill.mode === 'auto'}
                    value={refill.amount}
                    onChange={(e) => setSettings((s) => ({ ...s, refill: { ...s.refill, amount: Math.max(5, Number(e.target.value) || 5) } }))}
                    className="field w-24 font-mono"
                  />
                </label>
                {(refill.mode === 'auto' || autoSetup) && (
                  <label className="flex items-center gap-2">
                    at most per day
                    <input
                      type="number"
                      min={5}
                      step={5}
                      disabled={refill.mode === 'auto'}
                      value={refill.maxPerDay ?? refill.amount * 2}
                      onChange={(e) => setSettings((s) => ({ ...s, refill: { ...s.refill, maxPerDay: Math.max(5, Number(e.target.value) || 5) } }))}
                      className="field w-24 font-mono"
                    />
                  </label>
                )}
              </div>
            )}
            {refill.mode === 'auto' && (
              <p className="mt-3 text-[13px] text-mint">
                On · pulls {usd(refill.amount)} in USDC from {refill.wallet?.slice(0, 6)}…{refill.wallet?.slice(-4)} when your balance drops, at most{' '}
                {usd(refill.maxPerDay ?? refill.amount * 2)} a day and once an hour. Runs while the app is open.
              </p>
            )}
            {autoSetup && refill.mode !== 'auto' && (
              <div className="mt-4 rounded-lg border border-slate/60 bg-slate-dim/20 p-4 text-[13px] leading-relaxed text-mute">
                <p>
                  Your wallet will ask for two transactions on Ethereum (a few cents of gas) and one
                  signature. The limits live in a public contract: Mycel can only send your USDC to
                  its own deposit addresses, never more than {usd(refill.amount)} at a time,{' '}
                  {usd(refill.maxPerDay ?? refill.amount * 2)} a day, or once an hour, even if its
                  key were stolen. You can turn it off at any time.
                </p>
                <p className="mt-2 text-faint">
                  Privacy: this links your wallet address to your funding account at Mycel, and the
                  rule is visible on-chain. Refills move to your private balance right after they
                  arrive, so their timing is easier to correlate. Your chats stay unlinkable.
                </p>
                {autoStep && (
                  <p className="mt-3 flex items-center gap-2 text-ink">
                    <span className="size-1.5 animate-pulse rounded-full bg-mint" /> {autoStep}
                  </p>
                )}
                <div className="mt-4 flex gap-2">
                  <button type="button" className="btn" disabled={!!busy} onClick={turnOnAuto}>
                    {busy === 'auto' ? 'Setting up…' : 'Turn on'}
                  </button>
                  <button type="button" className="btn-ghost" disabled={!!busy} onClick={() => setAutoSetup(false)}>
                    Cancel
                  </button>
                </div>
              </div>
            )}
            {busy === 'auto' && refill.mode === 'auto' && autoStep && <p className="mt-3 text-[13px] text-ink">{autoStep}</p>}
            {!autoAvailable && refill.mode !== 'auto' && (
              <p className="mt-3 text-[12px] leading-relaxed text-faint">
                {session.kind === 'wallet'
                  ? 'Automatic refill is not available yet.'
                  : 'Automatic refill needs a connected wallet (it pulls USDC from it).'}
              </p>
            )}
          </div>
        </div>
      </div>
    </div>
  )
}
