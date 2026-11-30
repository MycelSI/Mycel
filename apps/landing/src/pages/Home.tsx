import Thread from '../components/Thread'
import { APP_URL } from '../components/Nav'
import { SeenTable, splitId, tags, usd, useModels } from '../components/parts'
import { Link, useTitle } from '../router'

function Hero() {
  return (
    <section className="relative overflow-hidden">
      {/* Le rendu du logo, et le titre posé sur son chapeau (aplat ardoise : le texte reste
          lisible, la tige lumineuse passe en dessous). Positions en % de l'image. */}
      <div className="relative left-1/2 -mt-[40px] w-[1100px] -translate-x-1/2 sm:-mt-[90px] sm:w-[1600px]">
        <img
          src="/hero.webp"
          srcSet="/hero-1500.webp 1500w, /hero.webp 3000w"
          sizes="(min-width: 640px) 1600px, 1100px"
          alt=""
          className="pointer-events-none w-full opacity-90"
        />
        <h1 className="absolute left-1/2 top-[36%] w-[92vw] max-w-[1000px] -translate-x-1/2 -translate-y-1/2 text-center text-[44px] font-normal leading-[1.02] tracking-[-0.035em] [text-shadow:0_2px_40px_rgb(5_8_12/0.7)] sm:text-[84px]">
          The AI no one can read
        </h1>
      </div>
      <div className="relative mx-auto -mt-[40px] max-w-6xl px-6 pb-28 text-center sm:-mt-[45px]">
        <p className="mx-auto max-w-2xl font-mono text-[13px] text-mute sm:text-[14px]">
          Encrypted on your device · Computed in GPU enclaves · Relayed by Mycel
        </p>
        <div className="mt-10 flex flex-wrap items-center justify-center gap-3">
          <a
            href={APP_URL}
            className="rounded-full bg-ink px-6 py-3 text-[15px] font-medium text-night transition hover:bg-glow"
          >
            Open the app
          </a>
          <Link
            href="/#follow"
            className="rounded-full border border-rule px-6 py-3 text-[15px] text-mute transition hover:border-slate hover:text-ink"
          >
            Follow a message
          </Link>
        </div>
        <p className="mt-6 text-[13px] text-faint">No email. No password. Pay in USDC, Zcash or Monero.</p>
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
        {(models ?? Array.from({ length: 6 }, () => null)).slice(0, 6).map((m, i) => (
          <div key={m?.id ?? i} className="bg-night p-5">
            {m ? (
              <>
                <p className="font-mono text-[11px] text-faint">{splitId(m.id).org}</p>
                <p className="mt-1 text-[16px] text-ink">{splitId(m.id).name}</p>
                <p className="mt-3 font-mono text-[12px] text-mute">
                  {usd(m.price_usd_per_million.input)} in · {usd(m.price_usd_per_million.output)} out / 1M tokens
                </p>
                <p className="mt-2 flex flex-wrap gap-1.5">
                  {tags(m).map((t) => (
                    <span key={t} className="rounded border border-rule px-1.5 py-0.5 font-mono text-[10px] text-faint">
                      {t}
                    </span>
                  ))}
                </p>
              </>
            ) : (
              <div className="h-[86px] animate-pulse rounded bg-deep" />
            )}
          </div>
        ))}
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
    </>
  )
}
