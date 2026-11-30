import { useMemo, useState } from 'react'
import { APP_URL } from '../components/Nav'
import { PageHead, splitId, useModels, type Model } from '../components/parts'
import { autoPick, cost, isUncensored, ModelLogo, modelHref, tasks, type Task } from '../lib/models'
import { Link, useTitle } from '../router'

function money(n: number) {
  return n >= 100 ? `$${n.toFixed(0)}` : `$${n.toFixed(2)}`
}

const defaults: Record<Task, number> = { quick: 300, writing: 20, coding: 120, analysis: 15 }

function Calculator({ models }: { models: Model[] }) {
  const pool = models.filter((m) => !isUncensored(m))
  const priciest = [...pool].sort((a, b) => b.price_usd_per_million.output - a.price_usd_per_million.output)[0]
  const [counts, setCounts] = useState(defaults)
  const [baseId, setBaseId] = useState(priciest?.id ?? '')
  const base = pool.find((m) => m.id === baseId) ?? priciest

  const { always, auto } = useMemo(() => {
    let always = 0
    let auto = 0
    for (const t of tasks) {
      const n = counts[t.key]
      always += n * cost(base, t.input, t.output)
      const pick = autoPick(models, t.key)
      auto += n * (pick ? cost(pick, t.input, t.output) : 0)
    }
    return { always, auto }
  }, [counts, base, models])
  const saved = always - auto
  const pct = always > 0 ? Math.round((saved / always) * 100) : 0

  return (
    <>
    <div className="grid gap-6 rounded-2xl border border-rule bg-deep/40 p-6 sm:p-8 lg:grid-cols-[1.3fr_1fr]">
      <div>
        <p className="label">Your month</p>
        <div className="mt-5 space-y-6">
          {tasks.map((t) => (
            <div key={t.key}>
              <div className="flex items-baseline justify-between gap-4">
                <label htmlFor={`n-${t.key}`} className="text-[15px] text-ink">
                  {t.label}
                </label>
                <span className="font-mono text-[13px] text-mute">{counts[t.key]} / month</span>
              </div>
              <input
                id={`n-${t.key}`}
                type="range"
                min={0}
                max={t.key === 'quick' ? 2000 : 500}
                step={5}
                value={counts[t.key]}
                onChange={(e) => setCounts({ ...counts, [t.key]: Number(e.target.value) })}
                className="mt-2 w-full accent-[var(--color-mint)]"
              />
              <p className="text-[12px] text-faint">{t.example}</p>
            </div>
          ))}
        </div>
        <label className="mt-8 flex flex-wrap items-center gap-3 text-[14px] text-mute">
          Compared with always using
          <select
            value={base?.id}
            onChange={(e) => setBaseId(e.target.value)}
            className="rounded-md border border-rule bg-night px-2 py-1.5 text-ink"
          >
            {pool.map((m) => (
              <option key={m.id} value={m.id}>
                {splitId(m.id).name}
              </option>
            ))}
          </select>
        </label>
      </div>

      <div className="flex flex-col justify-between rounded-xl border border-slate/60 bg-gradient-to-b from-slate-dim/50 to-night p-6">
        <div>
          <p className="label">Estimated monthly cost</p>
          <div className="mt-5 flex items-baseline justify-between border-b border-rule pb-4">
            <span className="text-[14px] text-mute">Always {splitId(base?.id ?? '').name}</span>
            <span className="font-mono text-[18px] text-mute line-through decoration-faint">{money(always)}</span>
          </div>
          <div className="mt-4 flex items-baseline justify-between">
            <span className="text-[14px] text-ink">Auto mode</span>
            <span className="font-mono text-[28px] text-ink">{money(auto)}</span>
          </div>
        </div>
        <div className="mt-8">
          <p className="text-[44px] font-medium leading-none tracking-tight text-mint">
            {pct > 0 ? `−${pct}%` : '—'}
          </p>
          <p className="mt-2 text-[14px] text-mute">
            {saved > 0 ? `${money(saved)} saved each month` : 'Auto costs the same here'}
          </p>
          <p className="mt-6 text-[12px] leading-relaxed text-faint">
            Live prices, typical request sizes. You only ever pay the tokens actually used.
          </p>
        </div>
      </div>
    </div>
    <Subscriptions auto={auto} />
    </>
  )
}

/** Prix publics des abonnements, relevés en novembre 2026 (à revérifier de temps en temps). */
const subscriptions: [name: string, monthly: number, note: string][] = [
  ['ChatGPT Plus', 20, 'usage caps; conversations stored and readable by the provider'],
  ['Claude Pro', 20, 'usage caps; conversations stored and readable by the provider'],
  ['Maple Pro', 20, 'confidential computing'],
  ['Venice Pro', 18, 'conversations kept in your browser'],
  ['Proton Lumo Plus', 12.99, 'encrypted history'],
]

function Subscriptions({ auto }: { auto: number }) {
  const max = Math.max(20, auto)
  const rows: [string, number, string, boolean][] = [
    ['Mycel, Auto mode', auto, 'what your sliders above would cost', true],
    ...subscriptions.map(([n, m, note]) => [n, m, note, false] as [string, number, string, boolean]),
  ]
  return (
    <div className="mt-6 rounded-2xl border border-rule p-6 sm:p-8">
      <p className="label">Compared with a subscription</p>
      <p className="mt-3 max-w-2xl text-[15px] text-mute">
        Most people pay a flat monthly fee for AI, used or not. Here is the same month next to the
        usual plans.
      </p>
      <div className="mt-6 space-y-3">
        {rows.map(([name, monthly, note, mine]) => (
          <div key={name} className="grid items-center gap-x-4 gap-y-1 sm:grid-cols-[190px_1fr_90px]">
            <span className={`text-[14px] ${mine ? 'text-ink' : 'text-mute'}`}>{name}</span>
            <span className="relative h-2.5 overflow-hidden rounded-full bg-deep">
              <span
                className={`absolute inset-y-0 left-0 rounded-full ${mine ? 'bg-mint shadow-[0_0_10px_var(--color-mint)]' : 'bg-slate'}`}
                style={{ width: `${Math.max(1.5, (monthly / max) * 100)}%` }}
              />
            </span>
            <span className={`font-mono text-[13px] sm:text-right ${mine ? 'text-mint' : 'text-mute'}`}>
              {money(monthly)}
              {mine ? '' : '/mo'}
            </span>
            <span className="text-[12px] text-faint sm:col-start-2">{note}</span>
          </div>
        ))}
      </div>
      <p className="mt-6 text-[12px] leading-relaxed text-faint">
        Subscription prices are the providers’ public monthly prices as of November 2026, and include
        usage limits that differ by plan. Mycel has no limit beyond your balance.
      </p>
    </div>
  )
}

export default function Pricing() {
  useTitle('Pricing')
  const { models, failed } = useModels()
  return (
    <>
      <PageHead label="Pricing" title="Pay for the words. Nothing else.">
        <p>
          No subscription, no seat, no tier. You top up a balance and each request costs its tokens,
          at the price of the model that answers it. Pick one yourself, or let Auto pick the right one
          each time.
        </p>
      </PageHead>

      <div className="mx-auto max-w-6xl px-6">
        <div className="grid gap-4 md:grid-cols-2">
          <div className="rounded-xl border border-rule p-6">
            <p className="label">You choose</p>
            <h2 className="mt-3 text-xl font-medium">One model, every time</h2>
            <p className="mt-3 text-[15px] leading-relaxed text-mute">
              Pick any model and its price per million tokens applies. Good when you know what you
              want — a large model for a hard problem, an uncensored one for open conversation.
            </p>
            <Link href="/models" className="mt-5 inline-block text-[14px] text-ink underline decoration-faint underline-offset-4 hover:decoration-mint">
              Models and prices
            </Link>
          </div>
          <div className="rounded-xl border border-slate/60 bg-gradient-to-b from-slate-dim/40 to-night p-6">
            <p className="label">
              Auto · <span className="text-glow/80">coming with the app</span>
            </p>
            <h2 className="mt-3 text-xl font-medium">The right model for each request</h2>
            <p className="mt-3 text-[15px] leading-relaxed text-mute">
              The app looks at what you ask and routes it to the most cost-effective model that does
              it well: an article to DeepSeek, code to Qwen, a quick question to a small fast model.
              That decision happens <span className="text-ink">on your device</span>, before
              encryption — Mycel never reads the request to choose.
            </p>
          </div>
        </div>

        <h2 className="mt-20 text-2xl font-medium tracking-tight">How Auto chooses</h2>
        <div className="mt-6 overflow-hidden rounded-xl border border-rule">
          {tasks.map((t) => {
            const m = models ? autoPick(models, t.key) : undefined
            return (
              <div key={t.key} className="grid items-center gap-3 border-b border-rule/70 px-5 py-4 last:border-0 sm:grid-cols-[1fr_1.2fr_120px]">
                <span>
                  <span className="block text-[15px] text-ink">{t.label}</span>
                  <span className="text-[13px] text-faint">{t.example}</span>
                </span>
                {m ? (
                  <Link href={modelHref(m.id)} className="flex items-center gap-3 hover:text-glow">
                    <ModelLogo id={m.id} size={30} />
                    <span className="text-[14px] text-ink">{splitId(m.id).name}</span>
                  </Link>
                ) : (
                  <span className="h-8 animate-pulse rounded bg-deep" />
                )}
                <span className="font-mono text-[13px] text-mute sm:text-right">
                  {m ? `≈ $${cost(m, t.input, t.output).toFixed(4)}` : ''}
                </span>
              </div>
            )
          })}
        </div>

        <h2 className="mt-20 text-2xl font-medium tracking-tight">How much Auto saves you</h2>
        <p className="mt-3 max-w-2xl text-mute">Move the sliders to match how you’d use it.</p>
        <div className="mt-6">
          {models ? <Calculator models={models} /> : !failed && <div className="h-96 animate-pulse rounded-2xl bg-deep" />}
          {failed && <p className="text-mute">Prices are unavailable right now. Try again in a minute.</p>}
        </div>

        <h2 className="mt-20 text-2xl font-medium tracking-tight">Topping up</h2>
        <div className="mt-6 overflow-hidden rounded-xl border border-rule">
          {[
            ['USDC on Ethereum', 'Network and conversion fees, about 1–1.5%, shown before you pay.'],
            ['USDG on Robinhood Chain', 'Same, plus a small bridge fee.'],
            ['Zcash', 'Exchange fee added, about 1.5–3% depending on the amount.'],
            ['Monero', 'Exchange fee added, about 2–4%; from roughly $75 per top-up.'],
          ].map(([k, v]) => (
            <div key={k} className="grid gap-1 border-b border-rule/70 px-5 py-4 last:border-0 sm:grid-cols-[260px_1fr]">
              <span className="text-[15px] text-ink">{k}</span>
              <span className="text-[14px] text-mute">{v}</span>
            </div>
          ))}
        </div>
        <p className="mt-4 text-[14px] text-faint">
          From $5 to $1,000 per top-up. Every top-up gets its own deposit address. Unused balance never
          expires.
        </p>

        <div className="mt-20 text-center">
          <a href={APP_URL} className="inline-block rounded-full bg-ink px-7 py-3.5 text-[15px] font-medium text-night hover:bg-glow">
            Open the app
          </a>
        </div>
      </div>
    </>
  )
}
