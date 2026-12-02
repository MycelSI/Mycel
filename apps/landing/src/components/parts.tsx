import { useEffect, useState } from 'react'
import { Link } from '../router'
import { GitHubMark, GITHUB_URL, groups, Logo } from './Nav'

export const API_URL = 'https://api.mycels.xyz'
export const X_URL = 'https://x.com/Mycelsi'

/** Logo X, dessiné ici : aucune ressource n'est chargée depuis X. */
export function XMark({ size = 14 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden="true" fill="currentColor">
      <path d="M18.244 2.25h3.308l-7.227 8.26 8.502 11.24H16.17l-5.214-6.817L4.99 21.75H1.68l7.73-8.835L1.254 2.25H8.08l4.713 6.231zm-1.161 17.52h1.833L7.084 4.126H5.117z" />
    </svg>
  )
}

export type Model = {
  id: string
  context_length: number
  max_output_length: number
  input_modalities: string[]
  features: string[]
  quantization: string
  root?: string
  output_modalities?: string[]
  price_usd_per_million: { input: number; output: number }
}

/** Catalogue public de la passerelle : modèles en enclave et prix Mycel. */
export function useModels() {
  const [models, setModels] = useState<Model[] | null>(null)
  const [failed, setFailed] = useState(false)
  useEffect(() => {
    fetch(`${API_URL}/mycel/models`)
      .then((r) => (r.ok ? r.json() : Promise.reject(r.status)))
      .then((d: { models: Model[] }) =>
        setModels([...d.models].sort((a, b) => a.price_usd_per_million.output - b.price_usd_per_million.output)),
      )
      .catch(() => setFailed(true))
  }, [])
  return { models, failed }
}

export function splitId(id: string) {
  const [org, ...rest] = id.split('/')
  return { org, name: rest.join('/').replace(/-TEE$/, '') }
}

export function tags(m: Model) {
  const t: string[] = []
  if (m.features?.includes('reasoning')) t.push('reasoning')
  if (m.features?.includes('tools')) t.push('tools')
  if (m.input_modalities?.includes('image')) t.push('vision')
  if (/uncensored|heretic/i.test(m.id)) t.push('uncensored')
  return t
}

export function usd(n: number) {
  // Sous un centime, quatre décimales : un prix minuscule ne doit pas s'afficher « $0.00 ».
  return n > 0 && n < 0.01 ? `$${n.toFixed(4)}` : `$${n.toFixed(2)}`
}

/** Ce que voit chaque partie. Le tableau doit rester vrai : le mettre à jour avec le code. */
const seen: [string, string, string, string][] = [
  ['Your words and the answers', 'no', 'no', 'yes'],
  ['That an account is active, and when', 'yes', 'Mycel’s traffic only', 'no'],
  ['Which model, and roughly how much', 'yes', 'yes', 'yes'],
  ['Your IP address while you chat', 'no (Tor built in)', 'no', 'no'],
  ['That someone opened the website', 'like any website*', 'no', 'no'],
  ['Which payment funded a conversation', 'not with credits', 'no', 'no'],
  ['Your name, email or phone', 'never asked', 'no', 'no'],
]

function Cell({ v }: { v: string }) {
  const tone = v === 'no' || v === 'never asked' ? 'text-mint' : v === 'yes' ? 'text-ink' : 'text-mute'
  return <td className={`px-4 py-3.5 font-mono text-[13px] ${tone}`}>{v}</td>
}

export function SeenTable() {
  return (
    <div className="overflow-x-auto rounded-xl border border-rule">
      <table className="w-full min-w-[620px] text-left">
        <thead>
          <tr className="border-b border-rule bg-deep/60">
            <th className="label px-4 py-3 font-normal">Who sees what</th>
            <th className="label px-4 py-3 font-normal">Mycel relay</th>
            <th className="label px-4 py-3 font-normal">Compute provider</th>
            <th className="label px-4 py-3 font-normal">GPU enclave</th>
          </tr>
        </thead>
        <tbody>
          {seen.map(([what, ...cols]) => (
            <tr key={what} className="border-b border-rule/70 last:border-0">
              <td className="px-4 py-3.5 text-[15px] text-ink">{what}</td>
              {cols.map((c, i) => (
                <Cell key={i} v={c} />
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  )
}

export function PageHead({ label, title, children }: { label: string; title: string; children?: React.ReactNode }) {
  return (
    <header className="mx-auto max-w-6xl px-6 pb-10 pt-20">
      <p className="label">{label}</p>
      <h1 className="mt-4 max-w-3xl text-balance text-4xl font-medium tracking-tight sm:text-5xl">{title}</h1>
      {children && <div className="mt-5 max-w-2xl text-[17px] leading-relaxed text-mute">{children}</div>}
    </header>
  )
}

export function Footer() {
  return (
    <footer className="mt-32 border-t border-rule">
      <div className="mx-auto grid max-w-[1400px] gap-10 px-6 py-14 sm:grid-cols-2 lg:grid-cols-[1.3fr_1fr_1.6fr_1fr] lg:px-10">
        <div>
          <Logo />
          <p className="mt-4 max-w-xs text-sm leading-relaxed text-faint">
            Anonymous by default · Tor built in · Encrypted to GPU enclaves · Decentralized compute on Bittensor
          </p>
        </div>
        {groups.map((g) => (
          <div key={g.label}>
            <p className="label">{g.label}</p>
            <ul className="mt-4 space-y-2 text-[14px] text-mute">
              {g.items.map((it) => (
                <li key={it.href}>
                  {it.href.startsWith('/') ? (
                    <Link href={it.href} className="hover:text-ink">{it.title}</Link>
                  ) : (
                    <a href={it.href} className="hover:text-ink">{it.title}</a>
                  )}
                </li>
              ))}
              {g.label === 'Product' && (
                <li><Link href="/pricing" className="hover:text-ink">Pricing</Link></li>
              )}
            </ul>
          </div>
        ))}
      </div>
      <div className="mx-auto flex max-w-[1400px] flex-wrap items-center justify-between gap-4 px-6 pb-10 lg:px-10">
        <span className="font-mono text-[12px] text-faint">
          © 2026 Mycel · No analytics, no cookies, no third-party scripts on this site.
        </span>
        <span className="flex items-center gap-2">
          <a
            href={X_URL}
            rel="noreferrer"
            aria-label="Mycel on X"
            title="Mycel on X"
            className="flex items-center gap-2 rounded-full border border-rule px-4 py-2 text-[13px] text-mute transition hover:border-slate hover:text-ink"
          >
            <XMark /> @Mycelsi
          </a>
          <a
            href={GITHUB_URL}
            rel="noreferrer"
            aria-label="Source code on GitHub"
            title="Source code on GitHub"
            className="flex items-center gap-2 rounded-full border border-rule px-4 py-2 text-[13px] text-mute transition hover:border-slate hover:text-ink"
          >
            <GitHubMark size={15} /> GitHub
          </a>
        </span>
      </div>
    </footer>
  )
}
