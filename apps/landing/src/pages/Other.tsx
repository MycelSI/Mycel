import { articles, findArticle } from '../content/articles'
import { PageHead, splitId, tags, usd, useModels } from '../components/parts'
import { APP_URL } from '../components/Nav'
import { Link, useTitle } from '../router'

export function Models() {
  useTitle('Models')
  const { models, failed } = useModels()
  return (
    <>
      <PageHead label="Product · Models" title="Every model here runs inside an enclave.">
        <p>
          Open-weight models served on confidential GPUs. The list and prices are live. Prices are
          per million tokens, in US dollars, paid from a prepaid balance.
        </p>
      </PageHead>
      <div className="mx-auto max-w-6xl px-6">
        {failed && <p className="text-mute">The model list is unavailable right now. Try again in a minute.</p>}
        {!failed && (
          <div className="overflow-x-auto rounded-xl border border-rule">
            <table className="w-full min-w-[760px] text-left">
              <thead>
                <tr className="border-b border-rule bg-deep/60">
                  {['Model', 'Context', 'Input', 'Output', ''].map((h) => (
                    <th key={h} className="label px-4 py-3 font-normal">
                      {h}
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {(models ?? []).map((m) => (
                  <tr key={m.id} className="border-b border-rule/70 last:border-0">
                    <td className="px-4 py-4">
                      <span className="block font-mono text-[11px] text-faint">{splitId(m.id).org}</span>
                      <span className="text-[15px] text-ink">{splitId(m.id).name}</span>
                    </td>
                    <td className="px-4 py-4 font-mono text-[13px] text-mute">{Math.round(m.context_length / 1024)}k</td>
                    <td className="px-4 py-4 font-mono text-[13px] text-mute">{usd(m.price_usd_per_million.input)}</td>
                    <td className="px-4 py-4 font-mono text-[13px] text-mute">{usd(m.price_usd_per_million.output)}</td>
                    <td className="px-4 py-4">
                      <span className="flex flex-wrap gap-1.5">
                        {tags(m).map((t) => (
                          <span key={t} className="rounded border border-rule px-1.5 py-0.5 font-mono text-[10px] text-faint">
                            {t}
                          </span>
                        ))}
                      </span>
                    </td>
                  </tr>
                ))}
                {!models &&
                  Array.from({ length: 8 }, (_, i) => (
                    <tr key={i} className="border-b border-rule/70">
                      <td colSpan={5} className="px-4 py-4">
                        <div className="h-8 animate-pulse rounded bg-deep" />
                      </td>
                    </tr>
                  ))}
              </tbody>
            </table>
          </div>
        )}
        <p className="mt-6 max-w-3xl text-sm leading-relaxed text-faint">
          “Uncensored” models are community fine-tunes with fewer refusals; they run under the same
          encryption and attestation as the others. Text and code only for now —{' '}
          <Link href="/soon" className="underline decoration-faint underline-offset-4 hover:text-ink">
            images, voice and video are coming
          </Link>
          .
        </p>
      </div>
    </>
  )
}

const soon: [status: string, title: string, text: string][] = [
  ['Live', 'Text and code', 'Chat, reasoning and coding models, end-to-end encrypted to verified enclaves.'],
  ['Live', 'Anonymous credits', 'Blind-signed credits that separate the account that pays from the one that talks.'],
  ['Next', 'Web app', 'Recovery phrase instead of a password, top-ups with a QR code, verified-enclave badge.'],
  ['Next', 'Nym mixnet access', 'Your IP address hidden from the Mycel relay.'],
  ['Planned', 'Image generation', 'Prompts and pictures sealed the same way as text.'],
  ['Planned', 'Voice', 'Speech in and out, transcribed and spoken inside the enclave.'],
  ['Planned', 'Video', 'Understanding and generation, when confidential GPUs can serve it.'],
  ['Planned', 'Mycel nodes', 'Run a node on your own computer to relay encrypted traffic, and earn a share of the revenue. No single operator carries it all.'],
  ['Planned', 'Desktop app and browser extension', 'Code that doesn’t depend on our server at every visit.'],
  ['Planned', 'Public source, reproducible builds', 'Anyone can rebuild Mycel and check it matches what runs.'],
]

export function Soon() {
  useTitle('Coming soon')
  return (
    <>
      <PageHead label="Product · Coming soon" title="Text and code today. The rest is growing.">
        <p>Mycel starts with what can be made private properly now, and adds the rest without loosening that.</p>
      </PageHead>
      <div className="mx-auto max-w-6xl px-6">
        <div className="overflow-hidden rounded-xl border border-rule">
          {soon.map(([status, title, text]) => (
            <div key={title} className="grid gap-2 border-b border-rule/70 px-5 py-5 last:border-0 sm:grid-cols-[110px_1fr]">
              <span className={`font-mono text-[12px] ${status === 'Live' ? 'text-mint' : status === 'Next' ? 'text-glow/70' : 'text-faint'}`}>
                {status === 'Live' ? '● ' : '○ '}
                {status}
              </span>
              <div>
                <p className="text-[16px] text-ink">{title}</p>
                <p className="mt-1 text-[15px] text-mute">{text}</p>
              </div>
            </div>
          ))}
        </div>
      </div>
    </>
  )
}

export function Learn() {
  useTitle('Learn')
  return (
    <>
      <PageHead label="Learn" title="How Mycel keeps your conversations yours.">
        <p>From the one-minute version to every cryptographic step — and the limits, too.</p>
      </PageHead>
      <div className="mx-auto max-w-6xl px-6">
        <div className="overflow-hidden rounded-xl border border-rule">
          {articles.map((a, i) => (
            <Link
              key={a.slug}
              href={`/learn/${a.slug}`}
              className="grid gap-2 border-b border-rule/70 px-5 py-6 transition last:border-0 hover:bg-deep/70 sm:grid-cols-[48px_1fr_90px]"
            >
              <span className="font-mono text-[12px] text-faint">0{i + 1}</span>
              <span>
                <span className="block text-[17px] text-ink">{a.title}</span>
                <span className="mt-1 block text-[15px] text-mute">{a.summary}</span>
              </span>
              <span className="font-mono text-[12px] text-faint sm:text-right">{a.minutes} min</span>
            </Link>
          ))}
        </div>
      </div>
    </>
  )
}

export function ArticlePage({ slug }: { slug: string }) {
  const a = findArticle(slug)
  useTitle(a?.title ?? 'Not found')
  if (!a) return <NotFound />
  const i = articles.indexOf(a)
  const next = articles[i + 1]
  return (
    <article className="mx-auto max-w-[720px] px-6 pt-20">
      <Link href="/learn" className="label hover:text-mute">
        ← Learn
      </Link>
      <h1 className="mt-6 text-balance text-4xl font-medium leading-tight tracking-tight sm:text-[44px]">{a.title}</h1>
      <p className="mt-4 font-mono text-[12px] text-faint">{a.minutes} min read</p>
      <div className="prose-mycel mt-10">{a.body()}</div>
      <div className="mt-16 flex flex-wrap items-center justify-between gap-6 border-t border-rule pt-8">
        {next ? (
          <Link href={`/learn/${next.slug}`} className="group">
            <span className="label">Next</span>
            <span className="mt-2 block text-[17px] text-ink group-hover:text-glow">{next.title} →</span>
          </Link>
        ) : (
          <span />
        )}
        <a href={APP_URL} className="rounded-full border border-slate px-5 py-2 text-[14px] text-ink hover:border-mint/60">
          Open the app
        </a>
      </div>
    </article>
  )
}

export function NotFound() {
  useTitle('Not found')
  return (
    <div className="mx-auto max-w-6xl px-6 py-40 text-center">
      <p className="label">404</p>
      <h1 className="mt-4 text-3xl font-medium">Nothing grows here.</h1>
      <Link href="/" className="mt-6 inline-block text-mute hover:text-ink">
        Back home →
      </Link>
    </div>
  )
}
