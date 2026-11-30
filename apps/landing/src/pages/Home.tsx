import Thread from '../components/Thread'
import { APP_URL, GitHubMark, GITHUB_URL } from '../components/Nav'
import { SeenTable, splitId, tags, usd, useModels } from '../components/parts'
import { ModelLogo, modelHref } from '../lib/models'
import { Link, useTitle } from '../router'

function Hero() {
  return (
    <section
      className="relative overflow-hidden pb-20"
      style={{ '--w': 'clamp(1000px, 150svh, 1700px)' } as React.CSSProperties}
    >
      {/* Le rendu du logo, à la taille de l'écran (largeur liée à la hauteur de la fenêtre :
          tout le haut de page tient dans un écran). Le titre est posé sur le chapeau (aplat
          ardoise, lisible) ; le point lumineux est à 86 % de la hauteur de l'image, le reste
          vient juste en dessous. Bords fondus dans le fond. */}
      <div
        className="relative left-1/2 w-[var(--w)] -translate-x-1/2 [container-type:inline-size]"
        style={{ marginTop: 'calc(var(--w) * -0.05)' }}
      >
        <img
          src="/hero.webp"
          srcSet="/hero-1500.webp 1500w, /hero.webp 3000w"
          sizes="(min-height: 900px) 1700px, 1500px"
          alt=""
          className="pointer-events-none w-full opacity-90 [mask-image:radial-gradient(ellipse_50%_50%_at_50%_45%,#000_55%,transparent_100%)]"
        />
        <h1 className="absolute left-1/2 top-[36%] w-[92vw] max-w-[1100px] -translate-x-1/2 -translate-y-1/2 text-center text-[min(5.3cqw,11vw)] font-normal leading-[1.02] tracking-[-0.035em] [text-shadow:0_2px_40px_rgb(5_8_12/0.7)]">
          The AI no one can read
        </h1>
      </div>
      <div className="relative mx-auto max-w-3xl px-6 text-center" style={{ marginTop: 'calc(var(--w) * -0.035)' }}>
        <p className="mx-auto max-w-2xl font-mono text-[13px] text-mute sm:text-[14px]">
          Encrypted on your device · Computed in GPU enclaves · Relayed by Mycel
        </p>
        <div className="mt-7 flex flex-wrap items-center justify-center gap-3">
          <a
            href={APP_URL}
            className="rounded-full bg-ink px-6 py-3 text-[15px] font-medium text-night transition hover:bg-glow"
          >
            Open the app
          </a>
          <a
            href={GITHUB_URL}
            rel="noreferrer"
            className="flex items-center gap-2.5 rounded-full border border-rule px-6 py-3 text-[15px] text-mute transition hover:border-slate hover:text-ink"
          >
            <GitHubMark /> View the code
          </a>
        </div>
        <p className="mt-5 text-[13px] text-faint">
          Open source: every line that touches your messages is verifiable on GitHub.
        </p>
      </div>
    </section>
  )
}

function Models() {
  const { models, failed } = useModels()
  if (failed) return null
  return (
    <section className="mx-auto max-w-6xl px-6 pt-28">
      <div className="flex flex-wrap items-end justify-between gap-4">
        <div>
          <p className="label">Running in enclaves right now</p>
          <h2 className="mt-4 text-3xl font-medium tracking-tight">Open models, sealed hardware.</h2>
        </div>
        <Link href="/models" className="text-[14px] text-mute hover:text-ink">
          All models and prices →
        </Link>
      </div>
      <div className="mt-8 grid gap-px overflow-hidden rounded-xl border border-rule bg-rule sm:grid-cols-2 lg:grid-cols-3">
        {(models ?? Array.from({ length: 6 }, () => null)).slice(0, 6).map((m, i) =>
          m ? (
            <Link key={m.id} href={modelHref(m.id)} className="group flex gap-4 bg-night p-5 transition hover:bg-deep/70">
              <ModelLogo id={m.id} />
              <span className="min-w-0">
                <span className="block font-mono text-[11px] text-faint">{splitId(m.id).org}</span>
                <span className="block truncate text-[16px] text-ink group-hover:text-glow">{splitId(m.id).name}</span>
                <span className="mt-2 block font-mono text-[12px] text-mute">
                  {usd(m.price_usd_per_million.input)} in · {usd(m.price_usd_per_million.output)} out / 1M
                </span>
                <span className="mt-2 flex flex-wrap gap-1.5">
                  {tags(m).map((t) => (
                    <span key={t} className="rounded border border-rule px-1.5 py-0.5 font-mono text-[10px] text-faint">
                      {t}
                    </span>
                  ))}
                </span>
              </span>
            </Link>
          ) : (
            <div key={i} className="bg-night p-5">
              <div className="h-[86px] animate-pulse rounded bg-deep" />
            </div>
          ),
        )}
      </div>
    </section>
  )
}

function Payment() {
  return (
    <section className="mx-auto grid max-w-6xl gap-12 px-6 pt-28 md:grid-cols-2">
      <div>
        <p className="label">Paying without an identity</p>
        <h2 className="mt-4 text-3xl font-medium tracking-tight">Your account is a secret. Not a profile.</h2>
      </div>
      <div className="space-y-5 text-[16px] leading-relaxed text-mute">
        <p>
          No sign-up form. Each top-up gets its own deposit address, payable in USDC, USDG, Zcash or
          Monero from any wallet or exchange.
        </p>
        <p>
          Then the balance can be turned into anonymous credits — signed blind, redeemed on a fresh
          account — so the account that paid is never the one that talks.
        </p>
        <Link href="/learn/anonymous-credits" className="inline-block text-ink underline decoration-faint underline-offset-4 hover:decoration-mint">
          How anonymous credits work
        </Link>
      </div>
    </section>
  )
}

export default function Home() {
  useTitle('')
  return (
    <>
      <Hero />
      <Thread />
      <section className="mx-auto max-w-6xl px-6 pt-28">
        <p className="label">No promises, just a list</p>
        <h2 className="mt-4 max-w-2xl text-3xl font-medium tracking-tight">What each party can actually see.</h2>
        <p className="mt-4 max-w-2xl text-mute">
          Privacy claims are easy. Here is the exact picture today, including what isn’t hidden yet.
        </p>
        <div className="mt-8">
          <SeenTable />
        </div>
        <Link href="/learn/what-mycel-can-still-see" className="mt-5 inline-block text-[14px] text-mute hover:text-ink">
          The details, and what we’re fixing →
        </Link>
      </section>
      <Models />
      <Payment />
      <Node />
      <Faq />
      <Closing />
    </>
  )
}

function Node() {
  return (
    <section className="mx-auto max-w-6xl px-6 pt-28">
      <div className="relative overflow-hidden rounded-2xl border border-rule bg-gradient-to-br from-slate-dim/50 via-night to-night px-8 pb-36 pt-14 sm:px-14">
        {/* Un fil de mycélium qui traverse le bloc, comme sur la bannière. */}
        <svg aria-hidden="true" viewBox="0 0 1000 200" preserveAspectRatio="none" className="pointer-events-none absolute inset-x-0 bottom-0 h-40 w-full opacity-60">
          <path d="M0 150 C 180 120, 300 175, 500 140 S 820 95, 1000 130" fill="none" className="thread" strokeWidth="1" />
          <path d="M0 175 C 220 160, 380 190, 560 165 S 860 150, 1000 170" fill="none" stroke="var(--color-rule)" strokeWidth="1" />
          {[120, 330, 500, 720, 880].map((x, i) => (
            <circle key={x} cx={x} cy={[128, 160, 140, 112, 118][i]} r={i === 2 ? 4 : 2} fill={i === 2 ? 'var(--color-glow)' : 'var(--color-mute)'} />
          ))}
        </svg>
        <div className="relative max-w-2xl">
          <p className="label">Coming soon · Mycel nodes</p>
          <h2 className="mt-4 text-3xl font-medium tracking-tight sm:text-4xl">Lend your connection. Earn from the network.</h2>
          <p className="mt-5 text-[16px] leading-relaxed text-mute">
            Soon anyone will be able to run a Mycel node on an ordinary computer: a small program that
            relays encrypted traffic. It never sees a message and never runs a model — it only carries
            sealed bytes, so no single operator, us included, carries all of it. Part of Mycel’s
            revenue goes to the nodes that do.
          </p>
          <Link href="/soon" className="mt-7 inline-block text-[14px] text-ink underline decoration-faint underline-offset-4 hover:decoration-mint">
            See the roadmap
          </Link>
        </div>
      </div>
    </section>
  )
}

const faq: [string, React.ReactNode][] = [
  [
    'Can Mycel read my conversations?',
    'No. Messages are encrypted on your device for one specific GPU enclave, after your device has checked that enclave’s hardware report. Mycel’s relay only forwards the encrypted bytes and has no key to open them.',
  ],
  [
    'What if Mycel’s servers were hacked?',
    <>
      An attacker would see what the relay sees: that accounts are active, balances, timing — not
      what anyone said. The weak point of any website is that its code is served on each visit, so a
      compromised server could try to serve altered code. Published build fingerprints, a desktop app
      and a browser extension are on the roadmap for that reason.{' '}
      <Link href="/learn/what-mycel-can-still-see">What Mycel can still see</Link>.
    </>,
  ],
  [
    'Can the company running the GPUs read my messages?',
    'The machines run in confidential mode: their memory is encrypted by the processor and the GPUs, and the operator can’t look inside. Your device only sends a message after verifying, from signed hardware reports, that this is the case and that the official software image is running.',
  ],
  [
    'Do you keep logs?',
    'No log per request, no IP logs on our web servers, no analytics. The relay keeps account balances and daily totals so billing works. Accounts are stored as a fingerprint of their secret, not as a name or email.',
  ],
  [
    'Why crypto, and not a card?',
    'A card payment comes with a name and a bank. Mycel accepts USDC and USDG, and private coins like Zcash and Monero, each top-up going to an address used once. Anonymous credits then separate the account that paid from the one that chats.',
  ],
  [
    'What happens if I lose my account?',
    'Nobody can recover it for you, because nobody knows it is yours. The app will give you a recovery phrase when you create an account: keep it somewhere safe, it is the account.',
  ],
  [
    'Are the models any good?',
    <>
      They are the leading open-weight models — Kimi, DeepSeek, GLM, Qwen, Gemma — strong at writing,
      reasoning and code. Text and code only for now.{' '}
      <Link href="/models">See all models and prices</Link>.
    </>,
  ],
]

function Faq() {
  return (
    <section className="mx-auto grid max-w-6xl gap-12 px-6 pt-28 md:grid-cols-[1fr_2fr]">
      <div>
        <p className="label">Questions</p>
        <h2 className="mt-4 text-3xl font-medium tracking-tight">The ones people ask first.</h2>
      </div>
      <div className="border-t border-rule">
        {faq.map(([q, a]) => (
          <details key={q} className="group border-b border-rule">
            <summary className="flex cursor-pointer list-none items-center justify-between gap-6 py-5 text-[17px] text-ink [&::-webkit-details-marker]:hidden">
              {q}
              <span aria-hidden="true" className="font-mono text-faint transition group-open:rotate-45">
                +
              </span>
            </summary>
            <div className="prose-mycel -mt-1 pb-6">
              <p>{a}</p>
            </div>
          </details>
        ))}
      </div>
    </section>
  )
}

function Closing() {
  return (
    <section className="mx-auto max-w-6xl px-6 pt-32 text-center">
      <img src="/logo.png" alt="" width={40} height={40} className="mx-auto size-10 opacity-90" />
      <h2 className="mx-auto mt-6 max-w-2xl text-balance text-4xl font-medium tracking-tight sm:text-5xl">
        Say it here. No one else will read it.
      </h2>
      <a
        href={APP_URL}
        className="mt-10 inline-block rounded-full bg-ink px-7 py-3.5 text-[15px] font-medium text-night transition hover:bg-glow"
      >
        Open the app
      </a>
    </section>
  )
}
