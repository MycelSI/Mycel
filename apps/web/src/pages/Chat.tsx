import { useEffect, useMemo, useRef, useState } from 'react'
import Markdown from '../components/Markdown'
import { useApp } from '../lib/app'
import { errorStatus, errorText } from '../lib/core'
import { newId, spentToday, type Conversation, type Message, type Verification } from '../lib/data'
import { costOf, ModelLogo, pick, shortName, tasks, usd, useModels } from '../lib/models'
import { Link, navigate, usePath } from '../router'

const MAX_TOKENS = 4096
/** Messages précédents envoyés avec une question (le contexte de la conversation). */
const HISTORY = 24
/** Consignes envoyées avec chaque conversation (chiffrées comme le reste). */
const SYSTEM_PROMPT = [
  'You are Mycel, a private AI assistant. The conversation is end-to-end encrypted.',
  "Always reply in the user's language.",
  'Be clear and well organized: short paragraphs, Markdown headings, lists and tables when they help, code in fenced blocks with the language.',
  'Never use LaTeX or $...$ math: write symbols directly (→, ×, ≤, ², √, π) and plain-text formulas.',
  'Be concise unless the user asks for detail.',
].join(' ')
/** Une vérification à l'avance par modèle au plus toutes les 4 min (une preuve partagée vit 5 min). */
const PREPARE_EVERY = 4 * 60_000
const prepared = new Map<string, number>()
/** Vérifications à l'avance encore en cours : l'envoi les attend au lieu de tout refaire. */
const preparing = new Map<string, Promise<unknown>>()

/** Temps écoulé depuis `since`, mis à jour chaque seconde. */
function Elapsed({ since }: { since: number }) {
  const [now, setNow] = useState(Date.now())
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), 1000)
    return () => clearInterval(t)
  }, [])
  return <span className="font-mono text-faint">{Math.max(0, Math.round((now - since) / 1000))}s</span>
}

function VerifiedBadge({ v, dev }: { v: Verification; dev: boolean }) {
  const [open, setOpen] = useState(false)
  return (
    <span className="relative">
      <button
        type="button"
        onClick={() => setOpen((o) => !o)}
        className="inline-flex items-center gap-1.5 rounded-full border border-mint/30 px-2 py-0.5 font-mono text-[11px] text-mint transition hover:border-mint/60"
        title="This answer came from a machine that proved, just before, that it is genuine confidential hardware running the official software."
      >
        <span className="size-1.5 rounded-full bg-mint shadow-[0_0_6px_var(--color-mint)]" />
        verified enclave
      </button>
      {open && (
        <span className="absolute bottom-full left-0 z-20 mb-2 block w-[340px] rounded-xl border border-rule bg-deep p-4 text-left text-[13px] leading-relaxed text-mute shadow-2xl">
          <span className="block text-ink">Checked on this device before sending</span>
          <span className="mt-2 block">
            Intel TDX: <span className="text-ink">{v.tcb}</span>, debug off, key and nonce bound.
          </span>
          <span className="block">
            Official image: <span className="text-ink">{v.image ?? '—'}</span>
          </span>
          <span className="block">
            GPUs: <span className="text-ink">{v.gpus.length ? v.gpus.join(', ') : '—'}</span>
          </span>
          {v.drandRound && (
            <span className="block">
              Fresh: drand round {v.drandRound}, {v.ageSecs}s old.
            </span>
          )}
          <span className="block">
            Machines serving this model: {v.total} ({v.verified} verified before sending)
          </span>
          {dev && (
            <pre className="scroll-thin mt-3 max-h-48 overflow-auto rounded bg-night p-2 font-mono text-[10px] text-faint">
              {JSON.stringify(v.raw, null, 2)}
            </pre>
          )}
        </span>
      )}
    </span>
  )
}

/** Texte qui se déroule en douceur : à chaque image, on avance d'une part du retard (au moins
 *  un caractère). Un gros paquet reçu d'un coup se déroule en ~0,2 s au lieu d'apparaître d'un
 *  bloc, et la fin n'est jamais retardée de plus de quelques images. */
function useSmoothText(target: string, live: boolean): string {
  const [shown, setShown] = useState(live ? 0 : target.length)
  const shownRef = useRef(shown)
  const targetRef = useRef(target)
  useEffect(() => {
    targetRef.current = target
  }, [target])
  useEffect(() => {
    let raf = 0
    const tick = () => {
      const goal = targetRef.current.length
      const n = shownRef.current
      if (n < goal) {
        shownRef.current = Math.min(goal, n + Math.max(1, Math.ceil((goal - n) / 12)))
        setShown(shownRef.current)
      }
      // Continue tant que la réponse arrive, puis jusqu'à avoir tout déroulé.
      if (live || shownRef.current < targetRef.current.length) raf = requestAnimationFrame(tick)
    }
    raf = requestAnimationFrame(tick)
    return () => cancelAnimationFrame(raf)
  }, [live, target])
  return target.slice(0, Math.min(shown, target.length))
}

function AnswerText({ text, live }: { text: string; live: boolean }) {
  const shown = useSmoothText(text, live)
  return (
    <div className={live ? 'typing' : undefined}>
      <Markdown text={shown} />
    </div>
  )
}

function Bubble({ m, dev, live = false }: { m: Message; dev: boolean; live?: boolean }) {
  if (m.role === 'user') {
    return (
      <div className="flex justify-end">
        <div className="max-w-[85%] whitespace-pre-wrap rounded-2xl rounded-br-md bg-slate-dim px-4 py-3 text-[15px] leading-relaxed text-ink">
          {m.content}
        </div>
      </div>
    )
  }
  return (
    <div className="max-w-[92%]">
      {m.error ? (
        <div className="rounded-xl border border-red-400/30 bg-red-400/5 px-4 py-3 text-[14px] text-red-300">{m.error}</div>
      ) : m.content ? (
        <AnswerText text={m.content} live={live} />
      ) : (
        <div className="flex items-center gap-2 text-[14px] text-faint">
          <span className="size-1.5 animate-pulse rounded-full bg-mint" /> Verifying the enclave and encrypting… <Elapsed since={m.ts} />
        </div>
      )}
      {(m.verification || m.model) && (
        <div className="mt-2 flex flex-wrap items-center gap-2.5 text-[12px] text-faint">
          {m.verification && <VerifiedBadge v={m.verification} dev={dev} />}
          {m.model && (
            <span className="flex items-center gap-1.5">
              <ModelLogo id={m.model} size={14} /> {shortName(m.model)}
            </span>
          )}
          {m.cost !== undefined && <span className="font-mono">{usd(m.cost)}</span>}
          {dev && m.tokens && (
            <span className="font-mono">
              {m.tokens.input} in · {m.tokens.output} out
            </span>
          )}
        </div>
      )}
    </div>
  )
}

function ModelPicker({ value, onChange }: { value: string; onChange: (id: string) => void }) {
  const models = useModels()
  const [open, setOpen] = useState(false)
  return (
    <div className="relative">
      <button
        type="button"
        onClick={() => setOpen((o) => !o)}
        className="flex items-center gap-2 rounded-full border border-rule px-3 py-1.5 text-[13px] text-mute transition hover:border-slate hover:text-ink"
      >
        <ModelLogo id={value} size={16} />
        {value === 'auto' ? 'Auto' : shortName(value)}
        <svg width="9" height="9" viewBox="0 0 10 10" aria-hidden="true">
          <path d="M1 3l4 4 4-4" fill="none" stroke="currentColor" strokeWidth="1.4" />
        </svg>
      </button>
      {open && (
        <div className="scroll-thin absolute bottom-full left-0 z-30 mb-2 max-h-[420px] w-[340px] overflow-y-auto rounded-xl border border-rule bg-deep p-1.5 shadow-2xl">
          {[{ id: 'auto' }, ...models].map((m) => {
            const full = models.find((x) => x.id === m.id)
            return (
              <button
                key={m.id}
                type="button"
                onClick={() => {
                  onChange(m.id)
                  setOpen(false)
                }}
                className={`flex w-full items-center gap-3 rounded-lg px-2.5 py-2 text-left transition hover:bg-slate-dim/70 ${value === m.id ? 'bg-slate-dim/50' : ''}`}
              >
                <ModelLogo id={m.id} size={22} />
                <span className="min-w-0 flex-1">
                  <span className="block truncate text-[14px] text-ink">{m.id === 'auto' ? 'Auto' : shortName(m.id)}</span>
                  <span className="block text-[12px] text-faint">
                    {m.id === 'auto'
                      ? 'The best value model for each request'
                      : full && `${usd(full.price_usd_per_million.input)} in · ${usd(full.price_usd_per_million.output)} out / 1M`}
                  </span>
                </span>
              </button>
            )
          })}
        </div>
      )}
    </div>
  )
}

export default function Chat() {
  const app = useApp()
  const { data, update, chat, balances, refreshBalances, toast } = app
  const models = useModels()
  const path = usePath()
  const id = path.startsWith('/c/') ? path.slice(3) : null
  const [draft, setDraft] = useState('')
  const [busy, setBusy] = useState(false)
  const [ephemeral, setEphemeral] = useState(false)
  const [scratch, setScratch] = useState<Conversation | null>(null)
  const [model, setModel] = useState(data.settings.defaultModel || 'auto')
  const bottom = useRef<HTMLDivElement>(null)

  const conv = useMemo(() => {
    if (scratch && (!id || scratch.id === id)) return scratch
    return data.conversations.find((c) => c.id === id) ?? null
  }, [data.conversations, id, scratch])

  useEffect(() => {
    bottom.current?.scrollIntoView({ block: 'end' })
  }, [conv?.messages.length, conv?.messages.at(-1)?.content])

  // Vérification à l'avance du modèle qui servira (à l'ouverture, puis pendant la frappe) :
  // à l'envoi, les preuves sont déjà vérifiées et le message part tout de suite.
  useEffect(() => {
    if (models.length === 0 || busy) return
    const t = window.setTimeout(() => {
      const target = pick(models, data.settings, model, draft).model
      if (target && Date.now() - (prepared.get(target.id) ?? 0) > PREPARE_EVERY) {
        prepared.set(target.id, Date.now())
        const p = chat
          .prepare(target.id)
          .catch(() => prepared.delete(target.id))
          .finally(() => preparing.delete(target.id))
        preparing.set(target.id, p)
      }
    }, 700)
    return () => window.clearTimeout(t)
  }, [models, draft, model, busy, chat, data.settings])

  const save = (c: Conversation) => {
    if (c.ephemeral) {
      setScratch({ ...c })
      return
    }
    update((d) => ({
      ...d,
      conversations: [c, ...d.conversations.filter((x) => x.id !== c.id)],
    }))
  }

  const send = async () => {
    const text = draft.trim()
    if (!text || busy) return
    const cap = data.settings.dailyCap
    if (cap > 0 && spentToday(data.usage) >= cap) {
      toast(`Daily spending cap reached (${usd(cap)}). Change it in Billing.`)
      return
    }
    const { model: m, task } = pick(models, data.settings, model, text)
    if (!m) {
      toast('Models are still loading, try again in a second.')
      return
    }
    setDraft('')
    setBusy(true)
    const base: Conversation = conv ?? {
      id: newId(),
      title: text.slice(0, 48),
      model,
      messages: [],
      updated: Date.now(),
      ephemeral,
    }
    if (!conv && !ephemeral) navigate(`/c/${base.id}`)
    const user: Message = { role: 'user', content: text, ts: Date.now() }
    let answer: Message = { role: 'assistant', content: '', ts: Date.now(), model: m.id }
    let current: Conversation = { ...base, messages: [...base.messages, user, answer], updated: Date.now() }
    if (ephemeral || base.ephemeral) setScratch(current)
    save(current)

    const history = [
      { role: 'system', content: SYSTEM_PROMPT },
      ...current.messages
        .slice(0, -1)
        .filter((x) => !x.error && x.content)
        .slice(-HISTORY)
        .map((x) => ({ role: x.role, content: x.content })),
    ]

    // Une vérification à l'avance de ce modèle est en cours : on l'attend (au plus 15 s), ses
    // preuves vérifiées servent à l'envoi.
    const pending = preparing.get(m.id)
    if (pending) await Promise.race([pending, new Promise((r) => setTimeout(r, 15_000))])

    // Solde à zéro : essai gratuit d'abord (s'il est disponible).
    if (balances.chat < 0.0005) {
      try {
        await chat.claimFree()
      } catch {
        /* pas d'essai disponible : la réponse dira quoi faire */
      }
    }

    let buffer = ''
    let flush = 0
    try {
      // Garde-fou : si le cœur WebAssembly plante, sa promesse ne se termine jamais.
      let lastActivity = Date.now()
      let watchdog = 0
      const stalled = new Promise<never>((_, reject) => {
        watchdog = window.setInterval(() => {
          if (Date.now() - lastActivity > 120_000) reject(new Error('No answer after 2 minutes. Reload the page and try again.'))
        }, 5_000)
      })
      const r = await Promise.race([
        chat.chat(m.id, history, MAX_TOKENS, (t: string) => {
          lastActivity = Date.now()
          buffer += t
          const now = performance.now()
          if (now - flush > 50) {
            flush = now
            answer = { ...answer, content: buffer }
            current = { ...current, messages: [...current.messages.slice(0, -1), answer] }
            save(current)
          }
        }),
        stalled,
      ]).finally(() => window.clearInterval(watchdog))
      const input = Number(r.usage?.prompt_tokens ?? 0)
      const output = Number(r.usage?.completion_tokens ?? 0)
      const cost = costOf(m, input, output)
      const a = r.attestation
      answer = {
        ...answer,
        content: buffer,
        cost,
        tokens: { input, output },
        verification: {
          verified: r.verified,
          total: r.total,
          tcb: a.tcb_status,
          image: a.official_image,
          gpus: (a.gpus ?? []).map((g: { model: string; name: string }) => g.model || g.name),
          drandRound: r.freshness?.drand_round,
          ageSecs: r.freshness?.age_secs,
          raw: r,
        },
      }
      update((d) => ({ ...d, usage: [...d.usage, { ts: Date.now(), model: m.id, cost, input, output }] }))
      if (task) answer.model = m.id
    } catch (e) {
      const status = errorStatus(e)
      answer = {
        ...answer,
        content: buffer,
        error:
          status === 402
            ? 'Your balance is empty. Free answers come back every two days — or top up to keep going.'
            : status === 429
              ? 'Too many requests right now. Wait a few seconds and try again.'
              : `Not sent: ${errorText(e)}`,
      }
    }
    current = { ...current, messages: [...current.messages.slice(0, -1), answer], updated: Date.now() }
    save(current)
    setBusy(false)
    refreshBalances()
  }

  const startNew = (eph: boolean) => {
    setScratch(null)
    setEphemeral(eph)
    navigate('/')
  }

  const remove = (cid: string) => {
    update((d) => ({ ...d, conversations: d.conversations.filter((c) => c.id !== cid) }))
    if (cid === id) navigate('/')
  }

  const free = balances.chat < 0.0005 && balances.freeNextAt > Date.now() / 1000
  const isEmpty = !conv || conv.messages.length === 0

  return (
    <div className="flex h-full">
      <aside className="hidden w-[260px] shrink-0 flex-col border-r border-rule md:flex">
        <div className="flex gap-2 p-3">
          <button type="button" className="btn flex-1 py-2" onClick={() => startNew(false)}>
            New chat
          </button>
          <button type="button" className="btn-ghost px-3 py-2" title="Ephemeral chat: never saved, not even on this device" onClick={() => startNew(true)}>
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.6" aria-hidden="true">
              <path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7S2 12 2 12zM3 3l18 18" />
            </svg>
          </button>
        </div>
        <div className="scroll-thin flex-1 overflow-y-auto px-2 pb-3">
          {data.conversations.length === 0 && <p className="px-3 py-4 text-[13px] text-faint">Your chats stay on this device, encrypted.</p>}
          {data.conversations.map((c) => (
            <div key={c.id} className={`group flex items-center rounded-lg ${c.id === id ? 'bg-slate-dim' : 'hover:bg-deep'}`}>
              <Link href={`/c/${c.id}`} className="min-w-0 flex-1 truncate px-3 py-2 text-[14px] text-mute group-hover:text-ink">
                {c.title || 'New chat'}
              </Link>
              <button type="button" onClick={() => remove(c.id)} className="mr-1 hidden px-2 text-faint hover:text-red-300 group-hover:block" title="Delete">
                ×
              </button>
            </div>
          ))}
        </div>
      </aside>

      <section className="flex min-w-0 flex-1 flex-col">
        <header className="flex h-14 items-center gap-3 border-b border-rule px-5">
          <span className="truncate text-[15px] text-ink">{conv?.title || (ephemeral ? 'Ephemeral chat' : 'New chat')}</span>
          {(ephemeral || conv?.ephemeral) && (
            <span className="rounded-full border border-rule px-2 py-0.5 font-mono text-[11px] text-faint">not saved</span>
          )}
          <span className="ml-auto flex items-center gap-2 text-[12px] text-faint">
            <span className="size-1.5 rounded-full bg-mint" /> End-to-end encrypted
          </span>
        </header>

        <div className="scroll-thin flex-1 overflow-y-auto">
          <div className="mx-auto max-w-[780px] space-y-6 px-5 py-8">
            {isEmpty ? (
              <div className="pt-[12vh] text-center">
                <img src="/logo.png" alt="" className="mx-auto size-10 opacity-90" />
                <h1 className="mt-5 text-3xl font-medium tracking-tight">What’s on your mind?</h1>
                <p className="mx-auto mt-3 max-w-md text-[15px] text-mute">
                  Only a verified enclave can read what you write here. Not Mycel, not the operator.
                </p>
                <div className="mx-auto mt-8 grid max-w-xl gap-2 sm:grid-cols-2">
                  {tasks.map((t) => (
                    <button key={t.key} type="button" onClick={() => setDraft('')} className="card px-4 py-3 text-left transition hover:border-slate">
                      <span className="block text-[14px] text-ink">{t.label}</span>
                      <span className="block text-[12px] text-faint">{t.example}</span>
                    </button>
                  ))}
                </div>
              </div>
            ) : (
              conv!.messages.map((m, i, all) => (
                <Bubble key={i} m={m} dev={data.settings.devMode} live={busy && i === all.length - 1} />
              ))
            )}
            <div ref={bottom} />
          </div>
        </div>

        <div className="border-t border-rule px-5 py-4">
          <div className="mx-auto max-w-[780px]">
            {balances.chat < 0.0005 && (
              <div className="mb-3 flex flex-wrap items-center gap-3 rounded-xl border border-slate/60 bg-slate-dim/30 px-4 py-3 text-[13px] text-mute">
                {free
                  ? `Free answers used. They come back ${new Date(balances.freeNextAt * 1000).toLocaleString()}.`
                  : 'Your balance is empty.'}
                <Link href="/billing" className="ml-auto text-ink underline decoration-faint underline-offset-4 hover:decoration-mint">
                  Top up
                </Link>
              </div>
            )}
            <div className="rounded-2xl border border-rule bg-deep/50 p-2 focus-within:border-slate">
              <textarea
                value={draft}
                onChange={(e) => setDraft(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter' && !e.shiftKey) {
                    e.preventDefault()
                    send()
                  }
                }}
                rows={Math.min(8, Math.max(2, draft.split('\n').length))}
                placeholder="Message Mycel — encrypted before it leaves this device"
                className="w-full resize-none bg-transparent px-3 py-2 text-[15px] text-ink outline-none placeholder:text-faint"
              />
              <div className="flex items-center gap-2 px-1">
                <ModelPicker
                  value={model}
                  onChange={(v) => {
                    setModel(v)
                    update((d) => ({ ...d, settings: { ...d.settings, defaultModel: v } }))
                  }}
                />
                <button type="button" className="btn ml-auto px-4 py-2" disabled={busy || !draft.trim()} onClick={send}>
                  {busy ? 'Answering…' : 'Send'}
                </button>
              </div>
            </div>
            <p className="mt-2 text-center text-[11px] text-faint">
              Balance {usd(balances.chat)} · Each answer shows its cost and the enclave it came from.
            </p>
          </div>
        </div>
      </section>
    </div>
  )
}
