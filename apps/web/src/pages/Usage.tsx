import { useMemo, useState } from 'react'
import { useApp } from '../lib/app'
import { ModelLogo, shortName, usd } from '../lib/models'

const ranges = [7, 30, 90] as const

function Chart({ days, values }: { days: string[]; values: number[] }) {
  const [hover, setHover] = useState<number | null>(null)
  const max = Math.max(...values, 0.0001)
  const W = 900
  const H = 220
  const step = W / Math.max(values.length, 1)
  const points = values.map((v, i) => [i * step + step / 2, H - 16 - (v / max) * (H - 40)] as const)
  const line = points.map(([x, y], i) => `${i ? 'L' : 'M'}${x},${y}`).join(' ')
  const area = `${line} L${points.at(-1)?.[0] ?? 0},${H - 16} L${points[0]?.[0] ?? 0},${H - 16} Z`
  return (
    <div className="relative">
      <svg viewBox={`0 0 ${W} ${H}`} className="h-[240px] w-full" onMouseLeave={() => setHover(null)}>
        <defs>
          <linearGradient id="fill" x1="0" x2="0" y1="0" y2="1">
            <stop offset="0%" stopColor="var(--color-mint)" stopOpacity="0.25" />
            <stop offset="100%" stopColor="var(--color-mint)" stopOpacity="0" />
          </linearGradient>
        </defs>
        {[0.25, 0.5, 0.75, 1].map((f) => (
          <line key={f} x1="0" x2={W} y1={H - 16 - f * (H - 40)} y2={H - 16 - f * (H - 40)} stroke="var(--color-rule)" strokeWidth="1" />
        ))}
        <path d={area} fill="url(#fill)" />
        <path d={line} fill="none" stroke="var(--color-glow)" strokeWidth="1.6" />
        {points.map(([x, y], i) => (
          <g key={i} onMouseEnter={() => setHover(i)}>
            <rect x={x - step / 2} y={0} width={step} height={H} fill="transparent" />
            {hover === i && <circle cx={x} cy={y} r="4" fill="var(--color-glow)" />}
          </g>
        ))}
      </svg>
      {hover !== null && (
        <div className="pointer-events-none absolute top-0 rounded-lg border border-rule bg-deep px-3 py-1.5 text-[12px]" style={{ left: `${(points[hover][0] / W) * 100}%`, transform: 'translateX(-50%)' }}>
          <span className="text-faint">{days[hover]}</span> <span className="font-mono text-ink">{usd(values[hover])}</span>
        </div>
      )}
      <div className="mt-1 flex justify-between font-mono text-[11px] text-faint">
        <span>{days[0]}</span>
        <span>{days.at(-1)}</span>
      </div>
    </div>
  )
}

export default function Usage() {
  const { data, balances } = useApp()
  const [range, setRange] = useState<(typeof ranges)[number]>(30)

  const { days, values, total, requests, tokens, byModel } = useMemo(() => {
    const start = new Date()
    start.setHours(0, 0, 0, 0)
    start.setDate(start.getDate() - (range - 1))
    const days: string[] = []
    const values: number[] = Array(range).fill(0)
    for (let i = 0; i < range; i++) {
      const d = new Date(start)
      d.setDate(start.getDate() + i)
      days.push(d.toLocaleDateString(undefined, { month: 'short', day: 'numeric' }))
    }
    const inRange = data.usage.filter((u) => u.ts >= start.getTime())
    const byModel = new Map<string, { cost: number; n: number }>()
    let tokens = 0
    for (const u of inRange) {
      const i = Math.floor((u.ts - start.getTime()) / 86_400_000)
      if (i >= 0 && i < range) values[i] += u.cost
      const m = byModel.get(u.model) ?? { cost: 0, n: 0 }
      byModel.set(u.model, { cost: m.cost + u.cost, n: m.n + 1 })
      tokens += u.input + u.output
    }
    return {
      days,
      values,
      total: values.reduce((a, b) => a + b, 0),
      requests: inRange.length,
      tokens,
      byModel: [...byModel.entries()].sort((a, b) => b[1].cost - a[1].cost),
    }
  }, [data.usage, range])

  return (
    <div className="scroll-thin h-full overflow-y-auto">
      <div className="mx-auto max-w-[1100px] px-6 py-10">
        <div className="flex flex-wrap items-end justify-between gap-4">
          <div>
            <p className="label">Usage</p>
            <h1 className="mt-3 text-3xl font-medium tracking-tight">What you spent, day by day.</h1>
          </div>
          <div className="flex rounded-full border border-rule p-1">
            {ranges.map((r) => (
              <button
                key={r}
                type="button"
                onClick={() => setRange(r)}
                className={`rounded-full px-4 py-1.5 text-[13px] transition ${range === r ? 'bg-slate-dim text-ink' : 'text-mute hover:text-ink'}`}
              >
                {r} days
              </button>
            ))}
          </div>
        </div>

        <div className="mt-8 grid gap-px overflow-hidden rounded-xl border border-rule bg-rule sm:grid-cols-4">
          {[
            ['Spent', usd(total)],
            ['Answers', String(requests)],
            ['Tokens', tokens.toLocaleString()],
            ['Balance', balances.known ? usd(balances.chat) : '…'],
          ].map(([k, v]) => (
            <div key={k} className="bg-night p-5">
              <p className="label">{k}</p>
              <p className="mt-2 font-mono text-2xl text-ink">{v}</p>
            </div>
          ))}
        </div>

        <div className="card mt-6 p-5">
          <Chart days={days} values={values} />
        </div>

        <h2 className="mt-10 text-lg font-medium">By model</h2>
        <div className="mt-4 overflow-hidden rounded-xl border border-rule">
          {byModel.length === 0 && <p className="px-5 py-6 text-[14px] text-faint">Nothing yet in this period.</p>}
          {byModel.map(([id, v]) => (
            <div key={id} className="flex items-center gap-3 border-b border-rule/70 px-5 py-3.5 last:border-0">
              <ModelLogo id={id} />
              <span className="flex-1 text-[14px] text-ink">{shortName(id)}</span>
              <span className="w-28 text-right font-mono text-[13px] text-mute">{v.n} answers</span>
              <span className="w-24 text-right font-mono text-[13px] text-ink">{usd(v.cost)}</span>
            </div>
          ))}
        </div>
        <p className="mt-6 text-[13px] leading-relaxed text-faint">
          These figures are computed on this device from your own answers; Mycel doesn’t keep a
          per-day history of your account. API calls made with your keys from other machines are
          billed to the same balance but don’t appear in this chart.
        </p>
      </div>
    </div>
  )
}
