// Familles de modèles (logo, description), et règles du mode Auto. Partagé par les pages
// Models, modèle et Pricing.
import type { Model } from '../components/parts'

export type Task = 'quick' | 'writing' | 'coding' | 'analysis'

type Family = {
  key: string
  label: string
  logo?: string
  /** Monogramme quand on n'a pas de logo. */
  mono: string
  about: string
}

const families: Family[] = [
  {
    key: 'deepseek',
    label: 'DeepSeek',
    logo: '/logos/deepseek.webp',
    mono: 'DS',
    about: 'DeepSeek’s open models: fluent long-form writing, solid reasoning, good value per token.',
  },
  {
    key: 'qwen',
    label: 'Qwen',
    logo: '/logos/qwen.webp',
    mono: 'Q',
    about: 'Alibaba’s Qwen family: fast and precise, especially at code, tools and structured output.',
  },
  {
    key: 'glm',
    label: 'GLM',
    logo: '/logos/glm.webp',
    mono: 'Z',
    about: 'Z.ai’s GLM models: large context windows and strong agentic and coding work.',
  },
  {
    key: 'gemma',
    label: 'Gemma',
    logo: '/logos/gemma.webp',
    mono: 'G',
    about: 'Google’s open Gemma models: compact, quick and inexpensive, with image understanding.',
  },
  {
    key: 'kimi',
    label: 'Kimi',
    mono: 'K',
    about: 'Moonshot AI’s Kimi: long, careful reasoning and analysis over large documents.',
  },
  {
    key: 'inkling',
    label: 'Inkling',
    mono: 'In',
    about: 'A compact community model tuned for open conversation.',
  },
  {
    key: 'ergo',
    label: 'Ergo',
    mono: 'Er',
    about: 'Amazon’s Ergo: a text model for writing, reasoning and long answers.',
  },
  {
    key: 'sn120',
    label: 'SN120',
    mono: '120',
    about: 'A small, very inexpensive model with image understanding, for quick everyday questions.',
  },
]

export function familyOf(id: string): Family {
  const low = id.toLowerCase()
  return (
    families.find((f) => low.includes(f.key)) ?? {
      key: 'other',
      label: id.split('/')[0],
      mono: id.split('/').pop()!.slice(0, 2),
      about: 'An open-weight model served in a confidential GPU enclave.',
    }
  )
}

export function ModelLogo({ id, size = 40 }: { id: string; size?: number }) {
  const f = familyOf(id)
  return (
    <span
      className="inline-grid shrink-0 place-items-center overflow-hidden rounded-[10px] border border-rule bg-deep"
      style={{ width: size, height: size }}
    >
      {f.logo ? (
        <img src={f.logo} alt="" width={size} height={size} className="size-full object-cover" />
      ) : (
        <span className="font-mono text-mint" style={{ fontSize: size * 0.36 }}>
          {f.mono}
        </span>
      )}
    </span>
  )
}

/** Chemin de la page d'un modèle. */
export function modelHref(id: string) {
  return `/models/${id}`
}

export function isUncensored(m: Model) {
  return /uncensored|heretic/i.test(m.id)
}

/** Tâches du mode Auto, avec une demande typique (jetons d'entrée et de sortie). */
export const tasks: { key: Task; label: string; example: string; input: number; output: number }[] = [
  { key: 'quick', label: 'Quick questions', example: 'a definition, a translation, a short email', input: 400, output: 350 },
  { key: 'writing', label: 'Writing and articles', example: 'a 1,500-word article or a cover letter', input: 900, output: 2200 },
  { key: 'coding', label: 'Coding', example: 'a function with its tests, a bug fix', input: 3500, output: 1500 },
  { key: 'analysis', label: 'Analysis and reasoning', example: 'a contract review, a long report', input: 9000, output: 2000 },
]

/** Modèle préféré par tâche, du plus souhaité au moins souhaité (selon ce qui est en ligne). */
const preferred: Record<Task, RegExp[]> = {
  quick: [/gemma-4-31B-turbo/i, /Qwen4-35B-A3B/i, /Qwen3\.8-27B-TEE/i],
  writing: [/DeepSeek-V4\.1-Flash/i, /DeepSeek-V4-Flash/i],
  coding: [/Qwen3\.8-27B-TEE/i, /Qwen3\.6-27B/i, /GLM-5\.2/i, /GLM-5\.1/i],
  analysis: [/DeepSeek-V4\.1-Flash/i, /GLM-5\.2/i, /Kimi-K3/i, /GLM-5\.1/i],
}

export function cost(m: Model, input: number, output: number) {
  return (input * m.price_usd_per_million.input + output * m.price_usd_per_million.output) / 1e6
}

/** Modèle choisi par le mode Auto pour une tâche, parmi les modèles en ligne. */
export function autoPick(models: Model[], task: Task): Model | undefined {
  const pool = models.filter((m) => !isUncensored(m))
  for (const re of preferred[task]) {
    const m = pool.find((x) => re.test(x.id))
    if (m) return m
  }
  const t = tasks.find((x) => x.key === task)!
  return [...pool].sort((a, b) => cost(a, t.input, t.output) - cost(b, t.input, t.output))[0]
}

export function tasksFor(models: Model[], m: Model): string[] {
  return tasks.filter((t) => autoPick(models, t.key)?.id === m.id).map((t) => t.label)
}
