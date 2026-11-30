import { useMemo, useState } from 'react'
import { APP_URL } from '../components/Nav'
import { PageHead, splitId, tags, usd, useModels, type Model } from '../components/parts'
import { cost, familyOf, ModelLogo, modelHref, tasks, tasksFor } from '../lib/models'
import { Link, useTitle } from '../router'
import { NotFound } from './Other'

const filters = ['all', 'reasoning', 'tools', 'vision', 'uncensored'] as const
type Filter = (typeof filters)[number]
const sorts = { price: 'Cheapest first', context: 'Largest context' } as const

function Tag({ t }: { t: string }) {
  return <span className="rounded border border-rule px-1.5 py-0.5 font-mono text-[10px] text-faint">{t}</span>
}

function Card({ m }: { m: Model }) {
  const { org, name } = splitId(m.id)
  return (
    <Link
      href={modelHref(m.id)}
      className="group flex flex-col rounded-xl border border-rule bg-night p-5 transition hover:border-slate hover:bg-deep/60"
    >
      <div className="flex items-start gap-3.5">
        <ModelLogo id={m.id} />
        <div className="min-w-0">
          <p className="truncate text-[16px] text-ink group-hover:text-glow">{name}</p>
          <p className="truncate font-mono text-[11px] text-faint">{org}</p>
        </div>
      </div>
      <p className="mt-4 line-clamp-2 text-[14px] leading-relaxed text-mute">{familyOf(m.id).about}</p>
      <p className="mt-4 flex flex-wrap gap-1.5">
        <span className="rounded border border-mint/30 px-1.5 py-0.5 font-mono text-[10px] text-mint">enclave</span>
        {tags(m).map((t) => (
          <Tag key={t} t={t} />
        ))}
      </p>
      <div className="mt-auto grid grid-cols-3 gap-2 border-t border-rule pt-4 font-mono text-[12px]">
        <span>
          <span className="block text-[10px] uppercase tracking-wider text-faint">In / 1M</span>
          <span className="text-ink">{usd(m.price_usd_per_million.input)}</span>
        </span>
        <span>
          <span className="block text-[10px] uppercase tracking-wider text-faint">Out / 1M</span>
          <span className="text-ink">{usd(m.price_usd_per_million.output)}</span>
        </span>
        <span>
          <span className="block text-[10px] uppercase tracking-wider text-faint">Context</span>
          <span className="text-ink">{Math.round(m.context_length / 1024)}k</span>
        </span>
      </div>
    </Link>
  )
}

export function Models() {
  useTitle('Models')
  const { models, failed } = useModels()
  const [filter, setFilter] = useState<Filter>('all')
  const [sort, setSort] = useState<keyof typeof sorts>('price')
  const shown = useMemo(() => {
    const list = (models ?? []).filter((m) => filter === 'all' || tags(m).includes(filter))
    return [...list].sort((a, b) =>
      sort === 'price'
        ? a.price_usd_per_million.output - b.price_usd_per_million.output
        : b.context_length - a.context_length,
    )
  }, [models, filter, sort])

  return (
    <>
      <PageHead label="Product · Models" title="Every model here runs inside an enclave.">
        <p>
          Open-weight models on confidential GPUs, each one verified by your device before it gets a
          single word. List and prices are live, per million tokens, in US dollars.
        </p>
      </PageHead>
      <div className="mx-auto max-w-6xl px-6">
        <div className="flex flex-wrap items-center gap-2">
          {filters.map((f) => (
            <button
              key={f}
              type="button"
              onClick={() => setFilter(f)}
              aria-pressed={filter === f}
              className="rounded-full border border-rule px-3.5 py-1.5 text-[13px] capitalize text-mute transition hover:text-ink aria-pressed:border-slate aria-pressed:bg-slate-dim aria-pressed:text-ink"
            >
              {f}
            </button>
          ))}
          <label className="ml-auto flex items-center gap-2 text-[13px] text-faint">
            Sort
            <select
              value={sort}
              onChange={(e) => setSort(e.target.value as keyof typeof sorts)}
              className="rounded-md border border-rule bg-night px-2 py-1.5 text-mute"
            >
              {Object.entries(sorts).map(([k, v]) => (
                <option key={k} value={k}>
                  {v}
                </option>
              ))}
            </select>
          </label>
        </div>
        {failed && <p className="mt-10 text-mute">The model list is unavailable right now. Try again in a minute.</p>}
        <div className="mt-6 grid gap-4 sm:grid-cols-2 lg:grid-cols-3">
          {models
            ? shown.map((m) => <Card key={m.id} m={m} />)
            : !failed && Array.from({ length: 9 }, (_, i) => <div key={i} className="h-[230px] animate-pulse rounded-xl bg-deep" />)}
        </div>
        <p className="mt-8 max-w-3xl text-sm leading-relaxed text-faint">
          “Uncensored” models are community fine-tunes with fewer refusals; same encryption and
          attestation as the others. Text and code only for now —{' '}
          <Link href="/soon" className="underline decoration-faint underline-offset-4 hover:text-ink">
            images, voice and video are coming
          </Link>
          . Not sure which to pick? <Link href="/pricing" className="underline decoration-faint underline-offset-4 hover:text-ink">Auto mode</Link> chooses for each request.
        </p>
      </div>
    </>
  )
}

function Fact({ k, children }: { k: string; children: React.ReactNode }) {
  return (
    <div className="grid grid-cols-[150px_1fr] gap-4 border-b border-rule/70 py-3.5 last:border-0">
      <span className="text-[14px] text-faint">{k}</span>
      <span className="text-[14px] text-ink">{children}</span>
    </div>
  )
}

export function ModelPage({ id }: { id: string }) {
  const { models, failed } = useModels()
  const m = models?.find((x) => x.id === id)
  useTitle(m ? splitId(m.id).name : 'Model')
  if (failed) return <p className="mx-auto max-w-6xl px-6 py-40 text-mute">The model list is unavailable right now.</p>
  if (!models) return <div className="mx-auto mt-24 h-72 max-w-6xl animate-pulse rounded-xl bg-deep px-6" />
  if (!m) return <NotFound />

  const { org, name } = splitId(m.id)
  const fam = familyOf(m.id)
  const best = tasksFor(models, m)
  const p = m.price_usd_per_million
  const cli = `mycel attest ${m.id}        # check every machine serving it
mycel chat ${m.id} "Hello"   # encrypted, streamed back`

  return (
    <div className="mx-auto max-w-6xl px-6 pt-16">
      <Link href="/models" className="label hover:text-mute">
        ← Models
      </Link>
      <div className="mt-8 flex flex-wrap items-center gap-5">
        <ModelLogo id={m.id} size={72} />
        <div>
          <h1 className="text-balance text-4xl font-medium tracking-tight sm:text-5xl">{name}</h1>
          <p className="mt-2 font-mono text-[13px] text-faint">
            {m.id} · by {org}
          </p>
        </div>
      </div>
      <p className="mt-6 flex flex-wrap gap-1.5">
        <span className="rounded border border-mint/30 px-2 py-0.5 font-mono text-[11px] text-mint">● verified enclave</span>
        {tags(m).map((t) => (
          <span key={t} className="rounded border border-rule px-2 py-0.5 font-mono text-[11px] text-faint">
            {t}
          </span>
        ))}
      </p>
      <p className="mt-6 max-w-2xl text-[17px] leading-relaxed text-mute">{fam.about}</p>
      {best.length > 0 && (
        <p className="mt-3 text-[15px] text-mute">
          Auto mode picks it for: <span className="text-ink">{best.join(', ').toLowerCase()}</span>.
        </p>
      )}

      <div className="mt-12 grid gap-10 lg:grid-cols-[1.2fr_1fr]">
        <div>
          <div className="grid grid-cols-2 gap-px overflow-hidden rounded-xl border border-rule bg-rule sm:grid-cols-4">
            {[
              ['Input', `${usd(p.input)}`, 'per 1M tokens'],
              ['Output', `${usd(p.output)}`, 'per 1M tokens'],
              ['Context', `${Math.round(m.context_length / 1024)}k`, 'tokens'],
              ['Max answer', `${Math.round(m.max_output_length / 1024)}k`, 'tokens'],
            ].map(([k, v, u]) => (
              <div key={k} className="bg-night p-5">
                <p className="label">{k}</p>
                <p className="mt-2 text-2xl tracking-tight text-ink">{v}</p>
                <p className="mt-1 text-[12px] text-faint">{u}</p>
              </div>
            ))}
          </div>

          <h2 className="mt-12 text-xl font-medium">What a request costs</h2>
          <div className="mt-4 overflow-hidden rounded-xl border border-rule">
            {tasks.map((t) => (
              <div key={t.key} className="flex items-center justify-between gap-4 border-b border-rule/70 px-5 py-3.5 last:border-0">
                <span className="text-[14px] text-mute">
                  <span className="text-ink">{t.label}</span> — {t.example}
                </span>
                <span className="shrink-0 font-mono text-[13px] text-ink">
                  ≈ ${cost(m, t.input, t.output) < 0.01 ? cost(m, t.input, t.output).toFixed(4) : cost(m, t.input, t.output).toFixed(3)}
                </span>
              </div>
            ))}
          </div>
          <p className="mt-3 text-[13px] text-faint">Estimates for a typical request; you pay the tokens actually used.</p>

          <h2 className="mt-12 text-xl font-medium">Use it</h2>
          <div className="mt-4 flex flex-wrap gap-3">
            <a href={APP_URL} className="rounded-full bg-ink px-5 py-2.5 text-[14px] font-medium text-night hover:bg-glow">
              Chat with {name}
            </a>
            <Link href="/api" className="rounded-full border border-rule px-5 py-2.5 text-[14px] text-mute hover:text-ink">
              Use it from code
            </Link>
          </div>
          <pre className="mt-5 overflow-x-auto rounded-xl border border-rule bg-deep px-5 py-4 font-mono text-[13px] leading-relaxed text-mute">
            <code>{cli}</code>
          </pre>
        </div>

        <div>
          <div className="rounded-xl border border-rule px-5 py-2">
            <Fact k="Model ID">
              <span className="font-mono text-[13px]">{m.id}</span>
            </Fact>
            <Fact k="Family">{fam.label}</Fact>
            <Fact k="Modalities">
              {(m.input_modalities ?? ['text']).join(', ')} in → {(m.output_modalities ?? ['text']).join(', ')} out
            </Fact>
            <Fact k="Precision">{m.quantization?.toUpperCase()}</Fact>
            <Fact k="Features">{(m.features ?? []).join(', ').replace(/_/g, ' ') || '—'}</Fact>
            {m.root && (
              <Fact k="Open weights">
                <a
                  href={`https://huggingface.co/${m.root}`}
                  rel="noreferrer"
                  className="underline decoration-faint underline-offset-4 hover:decoration-mint"
                >
                  {m.root}
                </a>
              </Fact>
            )}
          </div>

          <div className="mt-6 rounded-xl border border-slate/60 bg-gradient-to-b from-slate-dim/50 to-night p-6">
            <p className="label">How it’s protected</p>
            <ul className="mt-4 space-y-3 text-[14px] leading-relaxed text-mute">
              <li>
                <span className="text-ink">Sealed on your device</span> with ML-KEM-768 and
                ChaCha20-Poly1305, for this enclave’s key only.
              </li>
              <li>
                <span className="text-ink">Runs on Intel TDX with confidential NVIDIA GPUs</span> —
                memory the operator can’t read.
              </li>
              <li>
                <span className="text-ink">Checked before every message:</span> genuine hardware,
                official software image, fresh proof.
              </li>
            </ul>
            <Link href="/learn/verifying-the-machine" className="mt-5 inline-block text-[14px] text-ink underline decoration-faint underline-offset-4 hover:decoration-mint">
              How verification works
            </Link>
          </div>
        </div>
      </div>
    </div>
  )
}
