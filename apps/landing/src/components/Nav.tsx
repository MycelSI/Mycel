import { useEffect, useRef, useState } from 'react'
import { articles } from '../content/articles'
import { Link } from '../router'

export const APP_URL = 'https://app.mycels.xyz'

type Item = { href: string; title: string; text: string }

const product: Item[] = [
  { href: '/api', title: 'API', text: 'Encrypted inference for your own code.' },
  { href: '/models', title: 'Models', text: 'Every model running in an enclave, with live prices.' },
  { href: '/soon', title: 'Coming soon', text: 'Images, voice, video, and what’s next.' },
]

const learn: Item[] = articles.map((a) => ({ href: `/learn/${a.slug}`, title: a.title, text: a.summary }))

export function Logo({ className = '' }: { className?: string }) {
  return (
    <Link href="/" className={`flex items-center gap-2.5 ${className}`} aria-label="Mycel, home">
      <img src="/logo.png" alt="" width={26} height={26} className="size-[26px]" />
      <span className="text-[19px] font-medium tracking-tight">Mycel</span>
    </Link>
  )
}

function Menu({ label, items, wide }: { label: string; items: Item[]; wide?: boolean }) {
  const [open, setOpen] = useState(false)
  const root = useRef<HTMLDivElement>(null)
  // Avec une souris, le survol ouvre déjà le menu : le clic ne doit pas le refermer.
  const pointer = useRef('')
  useEffect(() => {
    if (!open) return
    const close = (e: Event) => {
      if (e instanceof KeyboardEvent ? e.key === 'Escape' : !root.current?.contains(e.target as Node)) setOpen(false)
    }
    addEventListener('pointerdown', close)
    addEventListener('keydown', close)
    return () => {
      removeEventListener('pointerdown', close)
      removeEventListener('keydown', close)
    }
  }, [open])

  return (
    <div ref={root} className="relative" onMouseEnter={() => setOpen(true)} onMouseLeave={() => setOpen(false)}>
      <button
        type="button"
        aria-expanded={open}
        onPointerDown={(e) => (pointer.current = e.pointerType)}
        onClick={() => {
          if (pointer.current === 'mouse') setOpen(true)
          else setOpen((o) => !o)
          pointer.current = ''
        }}
        className="flex items-center gap-1.5 rounded-md px-3 py-2 text-[14px] text-mute transition hover:text-ink aria-expanded:text-ink"
      >
        {label}
        <svg width="9" height="9" viewBox="0 0 10 10" aria-hidden="true" className={`transition ${open ? 'rotate-180' : ''}`}>
          <path d="M1 3l4 4 4-4" fill="none" stroke="currentColor" strokeWidth="1.4" />
        </svg>
      </button>
      {open && (
        <div className="absolute left-0 top-full pt-2">
          <div className={`rounded-xl border border-rule bg-deep/95 p-2 shadow-2xl shadow-black/60 backdrop-blur ${wide ? 'w-[440px]' : 'w-[320px]'}`}>
            {items.map((it) => (
              <Link
                key={it.href}
                href={it.href}
                onClick={() => setOpen(false)}
                className="block rounded-lg px-3 py-2.5 transition hover:bg-slate-dim/70"
              >
                <span className="block text-[14px] text-ink">{it.title}</span>
                <span className="mt-0.5 block text-[13px] leading-snug text-faint">{it.text}</span>
              </Link>
            ))}
          </div>
        </div>
      )}
    </div>
  )
}

export default function Nav() {
  const [sheet, setSheet] = useState(false)
  return (
    <header className="sticky top-0 z-40 border-b border-rule/60 bg-night/80 backdrop-blur-md">
      <nav className="mx-auto flex h-16 max-w-6xl items-center px-6">
        <Logo />
        <div className="ml-8 hidden items-center md:flex">
          <Menu label="Product" items={product} />
          <Menu label="Learn" items={learn} wide />
        </div>
        <a
          href={APP_URL}
          className="ml-auto hidden rounded-full border border-slate bg-slate-dim/50 px-4 py-1.5 text-[14px] text-ink transition hover:border-mint/60 hover:bg-slate-dim md:inline-block"
        >
          Open the app
        </a>
        <button
          type="button"
          className="ml-auto rounded-md p-2 text-mute md:hidden"
          aria-expanded={sheet}
          aria-label="Menu"
          onClick={() => setSheet((s) => !s)}
        >
          <svg width="20" height="20" viewBox="0 0 20 20" aria-hidden="true">
            <path d={sheet ? 'M5 5l10 10M15 5L5 15' : 'M3 7h14M3 13h14'} stroke="currentColor" strokeWidth="1.5" />
          </svg>
        </button>
      </nav>
      {sheet && (
        <div className="border-t border-rule bg-night px-6 pb-8 pt-4 md:hidden">
          {[
            ['Product', product],
            ['Learn', learn],
          ].map(([label, items]) => (
            <div key={label as string} className="mt-4">
              <p className="label">{label as string}</p>
              {(items as Item[]).map((it) => (
                <Link key={it.href} href={it.href} onClick={() => setSheet(false)} className="block py-2 text-[15px] text-ink">
                  {it.title}
                </Link>
              ))}
            </div>
          ))}
          <a href={APP_URL} className="mt-6 inline-block rounded-full border border-slate px-4 py-2 text-[14px]">
            Open the app
          </a>
        </div>
      )}
    </header>
  )
}
