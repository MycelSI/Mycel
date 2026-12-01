import { useApp } from '../lib/app'
import type { Task } from '../lib/data'
import { costOf, defaultFor, isUncensored, ModelLogo, shortName, tasks, usd, useModels } from '../lib/models'

export default function Models() {
  const { data, update } = useApp()
  const models = useModels()
  const routing = data.settings.routing

  const setRoute = (task: Task, id: string) =>
    update((d) => {
      const next = { ...d.settings.routing }
      if (id) next[task] = id
      else delete next[task]
      return { ...d, settings: { ...d.settings, routing: next } }
    })

  return (
    <div className="scroll-thin h-full overflow-y-auto">
      <div className="mx-auto max-w-[1000px] px-6 py-10">
        <p className="label">Models</p>
        <h1 className="mt-3 text-3xl font-medium tracking-tight">Every model runs in a verified enclave.</h1>

        <h2 className="mt-10 text-lg font-medium">Auto mode</h2>
        <p className="mt-2 max-w-2xl text-[14px] leading-relaxed text-mute">
          In Auto, this device guesses what kind of request you are making and picks a model for it.
          Mycel never reads your message to choose. Pick your own model for each kind of task.
        </p>
        <div className="card mt-4 divide-y divide-rule/70">
          {tasks.map((t) => {
            const def = defaultFor(models, t.key)
            const current = models.find((m) => m.id === routing[t.key]) ?? def
            return (
              <div key={t.key} className="flex flex-wrap items-center gap-4 p-5">
                <span className="min-w-[200px] flex-1">
                  <span className="block text-[14px] text-ink">{t.label}</span>
                  <span className="block text-[12px] text-faint">
                    {t.example} · about {usd(costOf(current, t.input, t.output))} each
                  </span>
                </span>
                <select value={routing[t.key] ?? ''} onChange={(e) => setRoute(t.key, e.target.value)} className="field w-auto min-w-[240px]">
                  <option value="">Default{def ? ` (${shortName(def.id)})` : ''}</option>
                  {models.map((m) => (
                    <option key={m.id} value={m.id}>
                      {shortName(m.id)}
                    </option>
                  ))}
                </select>
              </div>
            )
          })}
        </div>

        <h2 className="mt-12 text-lg font-medium">Catalog</h2>
        <div className="mt-4 overflow-hidden rounded-xl border border-rule">
          <div className="hidden gap-4 border-b border-rule px-5 py-2.5 sm:flex">
            <span className="label flex-1">Model</span>
            <span className="label w-24 text-right">Context</span>
            <span className="label w-24 text-right">Input / 1M</span>
            <span className="label w-24 text-right">Output / 1M</span>
          </div>
          {models.length === 0 && <p className="px-5 py-6 text-[14px] text-faint">Loading the models online now…</p>}
          {models.map((m) => (
            <div key={m.id} className="flex flex-wrap items-center gap-4 border-b border-rule/70 px-5 py-3.5 last:border-0">
              <span className="flex min-w-[220px] flex-1 items-center gap-3">
                <ModelLogo id={m.id} size={26} />
                <span className="min-w-0">
                  <span className="block truncate text-[14px] text-ink">{shortName(m.id)}</span>
                  <span className="block truncate font-mono text-[11px] text-faint">{m.id}</span>
                </span>
                {isUncensored(m.id) && <span className="rounded-full border border-rule px-2 py-0.5 text-[11px] text-mute">uncensored</span>}
                {m.input_modalities?.includes('image') && <span className="rounded-full border border-rule px-2 py-0.5 text-[11px] text-mute">vision</span>}
              </span>
              <span className="w-24 text-right font-mono text-[13px] text-mute">{Math.round(m.context_length / 1000)}k</span>
              <span className="w-24 text-right font-mono text-[13px] text-mute">{usd(m.price_usd_per_million.input)}</span>
              <span className="w-24 text-right font-mono text-[13px] text-ink">{usd(m.price_usd_per_million.output)}</span>
            </div>
          ))}
        </div>
        <p className="mt-4 text-[13px] text-faint">Only models currently served from attested enclaves are listed.</p>
      </div>
    </div>
  )
}
