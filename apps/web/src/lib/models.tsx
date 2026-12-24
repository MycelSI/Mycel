// Modèles : catalogue public (prix Mycel), logos, coût d'une réponse, et mode Auto.
import { useEffect, useState } from 'react'
import { API_URL } from './core'
import type { Settings, Task } from './data'

export type Model = {
  id: string
  context_length: number
  max_output_length: number
  input_modalities: string[]
  features: string[]
  price_usd_per_million: { input: number; output: number }
}

let cache: Promise<Model[]> | null = null

export function fetchModels(): Promise<Model[]> {
  cache ??= fetch(`${API_URL}/mycel/models`)
    .then((r) => (r.ok ? r.json() : Promise.reject(new Error(String(r.status)))))
    .then((d: { models: Model[] }) =>
      [...d.models].sort((a, b) => a.price_usd_per_million.output - b.price_usd_per_million.output),
    )
    .catch((e) => {
      cache = null
      throw e
    })
  return cache
}

export function useModels() {
  const [models, setModels] = useState<Model[]>([])
  useEffect(() => {
    fetchModels().then(setModels).catch(() => setModels([]))
  }, [])
  return models
}

export function shortName(id: string) {
  return id.split('/').pop()!.replace(/-TEE$/, '')
}

export function isUncensored(id: string) {
  return /uncensored|heretic/i.test(id)
}

export function costOf(m: Model | undefined, input: number, output: number) {
  if (!m) return 0
  return (input * m.price_usd_per_million.input + output * m.price_usd_per_million.output) / 1e6
}

const logos: [string, string | null, string][] = [
  ['deepseek', '/logos/deepseek.webp', 'DS'],
  ['qwen', '/logos/qwen.webp', 'Q'],
  ['glm', '/logos/glm.webp', 'Z'],
  ['gemma', '/logos/gemma.webp', 'G'],
  ['kimi', null, 'K'],
  ['inkling', null, 'In'],
  ['ergo', null, 'Er'],
  ['sn120', null, '120'],
]

export function ModelLogo({ id, size = 22 }: { id: string; size?: number }) {
  if (id === 'auto') {
    return (
      <span className="inline-grid shrink-0 place-items-center rounded-md border border-mint/40 bg-deep font-mono text-mint" style={{ width: size, height: size, fontSize: size * 0.42 }}>
        A
      </span>
    )
  }
  const low = id.toLowerCase()
  const [, logo, mono] = logos.find(([k]) => low.includes(k)) ?? ['', null, shortName(id).slice(0, 2)]
  return (
    <span className="inline-grid shrink-0 place-items-center overflow-hidden rounded-md border border-rule bg-deep" style={{ width: size, height: size }}>
      {logo ? (
        <img src={logo} alt="" className="size-full object-cover" />
      ) : (
        <span className="font-mono text-mint" style={{ fontSize: size * 0.4 }}>
          {mono}
        </span>
      )}
    </span>
  )
}

export const tasks: { key: Task; label: string; example: string; input: number; output: number }[] = [
  { key: 'quick', label: 'Quick questions', example: 'a definition, a translation, a short email', input: 400, output: 350 },
  { key: 'writing', label: 'Writing and articles', example: 'an article, a letter, a story', input: 900, output: 2200 },
  { key: 'coding', label: 'Coding', example: 'a function, a bug fix, a review', input: 3500, output: 1500 },
  { key: 'analysis', label: 'Analysis and reasoning', example: 'a contract, a long report, a hard problem', input: 9000, output: 2000 },
]

const preferred: Record<Task, RegExp[]> = {
  quick: [/gemma-4-31B-turbo/i, /Qwen4-35B-A3B/i, /Qwen3\.8-27B-TEE/i],
  writing: [/DeepSeek-V4\.1-Flash/i, /DeepSeek-V4-Flash/i],
  coding: [/Qwen3\.8-27B-TEE/i, /Qwen3\.6-27B/i, /GLM-5\.2/i, /GLM-5\.1/i],
  analysis: [/DeepSeek-V4\.1-Flash/i, /GLM-5\.2/i, /Kimi-K3/i, /GLM-5\.1/i],
}

/** Modèle par défaut d'une tâche, parmi ceux en ligne. */
export function defaultFor(models: Model[], task: Task): Model | undefined {
  const pool = models.filter((m) => !isUncensored(m.id))
  for (const re of preferred[task]) {
    const m = pool.find((x) => re.test(x.id))
    if (m) return m
  }
  const t = tasks.find((x) => x.key === task)!
  return [...pool].sort((a, b) => costOf(a, t.input, t.output) - costOf(b, t.input, t.output))[0]
}

/** Devine le genre de demande, sur l'appareil (Mycel ne lit jamais le message pour choisir). */
export function classify(text: string): Task {
  const t = text.toLowerCase()
  if (/```|\b(function|class|def |const |let |import |bug|stack ?trace|compile|typescript|python|rust|javascript|sql|regex|api|code)\b/.test(t)) {
    return 'coding'
  }
  if (text.length > 2500 || /\b(analy[sz]e|compare|contract|contrat|report|rapport|explain why|pourquoi|reason|prove|démontre)\b/.test(t)) {
    return 'analysis'
  }
  if (/\b(write|rédige|écris|article|essay|essai|story|histoire|blog|letter|lettre|post|speech)\b/.test(t)) {
    return 'writing'
  }
  return 'quick'
}

/** Modèle choisi pour un message : le choix de l'utilisateur, ou le mode Auto. */
export function pick(
  models: Model[],
  settings: Settings,
  chosen: string,
  text: string,
  needsImage = false,
): { model?: Model; task?: Task } {
  if (chosen !== 'auto') return { model: models.find((m) => m.id === chosen) }
  const task = classify(text)
  const mine = settings.routing[task]
  const m = models.find((x) => x.id === mine) ?? defaultFor(models, task)
  if (!needsImage || !m || seesImages(m)) return { model: m, task }
  // Image jointe : le modèle de la tâche ne voit pas, on prend le moins cher de ceux qui voient.
  return { model: defaultFor(models.filter(seesImages), task), task }
}

export function seesImages(m: Model) {
  return m.input_modalities.includes('image')
}

export function usd(n: number) {
  if (n === 0) return '$0'
  if (n < 0.0001) return '<$0.0001'
  if (n < 0.01) return `$${n.toFixed(4)}`
  return `$${n.toFixed(2)}`
}

/** Solde, au dix-millième : une réponse coûte souvent moins d'un cent, elle doit se voir. */
export function usdBalance(n: number) {
  if (n <= 0) return '$0'
  return n >= 1000 ? `$${n.toFixed(2)}` : `$${n.toFixed(4)}`
}
