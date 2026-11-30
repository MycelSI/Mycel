import { useEffect, useRef, useState } from 'react'
import { articles } from '../content/articles'
import { Link } from '../router'

export const APP_URL = 'https://app.mycels.xyz'

type Item = { href: string; title: string; text: string }
type Group = { label: string; items: Item[]; wide?: boolean }

export const groups: Group[] = [
  {
    label: 'Product',
    items: [
      { href: APP_URL, title: 'The app', text: 'Chat in your browser. No email, no password.' },
      { href: '/api', title: 'API', text: 'Encrypted inference for your own code.' },
      { href: '/models', title: 'Models', text: 'Every model running in an enclave, with live prices.' },
      { href: '/soon', title: 'Coming soon', text: 'Images, voice, video, nodes, and what’s next.' },
    ],
  },
  {
    label: 'Resources',
    wide: true,
    items: [
      ...articles.map((a) => ({ href: `/learn/${a.slug}`, title: a.title, text: a.summary })),
      { href: '/learn', title: 'All articles', text: 'How Mycel works, from the one-minute version to every step.' },
    ],
  },
  {
    label: 'Company',
    items: [
      { href: '/about', title: 'About', text: 'Why Mycel exists and what it believes.' },
      { href: '/security', title: 'Security', text: 'How we protect the system, and its known limits.' },
      { href: '/status', title: 'Status', text: 'Live checks of the API, models and payments.' },
    ],
  },
]

export function Logo({ className = '' }: { className?: string }) {
  return (
    <Link href="/" className={`flex items-center gap-2.5 ${className}`} aria-label="Mycel, home">
      <img src="/logo.png" alt="" width={26} height={26} className="size-[26px]" />
      <span className="text-[19px] font-medium tracking-tight">Mycel</span>
    </Link>
  )
}

function Menu({ label, items, wide }: Group) {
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
        className="flex items-center gap-1.5 rounded-md px-3.5 py-2 text-[15px] text-mute transition hover:text-ink aria-expanded:text-ink"
      >
        {label}
        <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true" className={`transition ${open ? 'rotate-180' : ''}`}>
          <path d="M1 3l4 4 4-4" fill="none" stroke="currentColor" strokeWidth="1.4" />
        </svg>
      </button>
      {open && (
        <div className="absolute right-0 top-full pt-2">
          <div className={`rounded-xl border border-rule bg-deep/95 p-2 shadow-2xl shadow-black/60 backdrop-blur ${wide ? 'w-[460px]' : 'w-[330px]'}`}>
            {items.map((it) => {
              const inner = (
                <>
                  <span className="block text-[14px] text-ink">{it.title}</span>
                  <span className="mt-0.5 block text-[13px] leading-snug text-faint">{it.text}</span>
                </>
              )
              const cls = 'block rounded-lg px-3 py-2.5 transition hover:bg-slate-dim/70'
              return it.href.startsWith('/') ? (
                <Link key={it.href} href={it.href} onClick={() => setOpen(false)} className={cls}>
                  {inner}
                </Link>
              ) : (
                <a key={it.href} href={it.href} className={cls}>
                  {inner}
                </a>
              )
            })}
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
      <nav className="mx-auto flex h-[68px] max-w-[1400px] items-center px-6 lg:px-10">
        <Logo />
        <div className="ml-auto hidden items-center gap-1 lg:flex">
          {groups.map((g) => (
            <Menu key={g.label} {...g} />
          ))}
          <Link href="/pricing" className="rounded-md px-3.5 py-2 text-[15px] text-mute transition hover:text-ink">
            Pricing
          </Link>
          <a
            href={APP_URL}
            className="ml-5 rounded-full border border-slate bg-slate-dim/50 px-5 py-2 text-[15px] text-ink transition hover:border-mint/60 hover:bg-slate-dim"
          >
            Open the app
          </a>
        </div>
        <button
          type="button"
          className="ml-auto rounded-md p-2 text-mute lg:hidden"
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
        <div className="max-h-[80vh] overflow-y-auto border-t border-rule bg-night px-6 pb-8 pt-4 lg:hidden">
          {groups.map((g) => (
            <div key={g.label} className="mt-4">
              <p className="label">{g.label}</p>
              {g.items.map((it) =>
                it.href.startsWith('/') ? (
                  <Link key={it.href} href={it.href} onClick={() => setSheet(false)} className="block py-2 text-[15px] text-ink">
                    {it.title}
                  </Link>
                ) : (
                  <a key={it.href} href={it.href} className="block py-2 text-[15px] text-ink">
                    {it.title}
                  </a>
                ),
              )}
            </div>
          ))}
          <Link href="/pricing" onClick={() => setSheet(false)} className="mt-6 block text-[15px] text-ink">
            Pricing
          </Link>
          <a href={APP_URL} className="mt-6 inline-block rounded-full border border-slate px-4 py-2 text-[14px]">
            Open the app
          </a>
        </div>
      )}
    </header>
  )
}
