// Données de l'app gardées sur l'appareil (chiffrées) : conversations, usage, réglages.

export type Role = 'user' | 'assistant'

export type Verification = {
  verified: number
  total: number
  tcb: string
  image: string | null
  gpus: string[]
  drandRound?: number
  ageSecs?: number
  raw?: unknown
}

/** Fichier joint à un message : le texte extrait (texte, code, PDF) ou une image réduite. */
export type Attachment = {
  name: string
  kind: 'text' | 'image'
  size: number
  text?: string
  truncated?: boolean
  dataUrl?: string
}

export type Message = {
  role: Role
  content: string
  attachments?: Attachment[]
  ts: number
  model?: string
  cost?: number
  tokens?: { input: number; output: number }
  verification?: Verification
  error?: string
}

export type Conversation = {
  id: string
  title: string
  model: string
  messages: Message[]
  updated: number
  /** Conversation éphémère : jamais enregistrée. */
  ephemeral?: boolean
}

export type UsageEntry = { ts: number; model: string; cost: number; input: number; output: number; api?: boolean }

export type Task = 'quick' | 'writing' | 'coding' | 'analysis'

export type Settings = {
  devMode: boolean
  /** Modèle choisi par tâche en mode Auto (sinon : choix par défaut). */
  routing: Partial<Record<Task, string>>
  /** Plafond de dépense par jour, en dollars (0 : aucun). */
  dailyCap: number
  refill: {
    mode: 'off' | 'reminder' | 'auto'
    below: number
    amount: number
    method: string
    /** Recharge automatique : plafond par jour (dollars), wallet relié, dernier prélèvement. */
    maxPerDay?: number
    wallet?: string
    lastPullAt?: number
  }
  defaultModel: string
  /** Passage des dépôts au solde privé : tout de suite, après un délai aléatoire, ou à la main. */
  autoMove?: 'instant' | 'delayed' | 'manual'
}

export type LocalData = {
  conversations: Conversation[]
  usage: UsageEntry[]
  settings: Settings
  /** Guide de démarrage déjà vu. */
  tutorialDone?: boolean
  /** Passage automatique au solde privé : pas avant cette date (délai aléatoire). */
  moveAfter?: number
  /** Crédits anonymes retirés mais pas encore déposés (repris au prochain passage). */
  pendingTokens: unknown[]
  /** Onglet Mining : portefeuilles suivis (sur l'appareil seulement). */
  mining?: { wallets: string[] }
  /** Recharges en attente de confirmation. */
  topups: {
    invoice: string
    credit: number
    method: string
    created: number
    auto?: boolean
    /** Fin de validité du devis (secondes Unix) et devis complet, pour le réafficher. */
    expires?: number
    quote?: unknown
  }[]
  /** Dernier dépôt crédité, affiché dans Billing jusqu'à ce qu'on le ferme. */
  lastCredit?: { amount: number; at: number }
}

export const emptyData: LocalData = {
  conversations: [],
  usage: [],
  pendingTokens: [],
  topups: [],
  settings: {
    devMode: false,
    routing: {},
    dailyCap: 0,
    refill: { mode: 'reminder', below: 1, amount: 10, method: 'ethereum:usdc' },
    defaultModel: 'auto',
  },
}

export function newId() {
  return Array.from(crypto.getRandomValues(new Uint8Array(8)), (b) => b.toString(16).padStart(2, '0')).join('')
}

export function spentToday(usage: UsageEntry[]) {
  const start = new Date()
  start.setHours(0, 0, 0, 0)
  return usage.filter((u) => u.ts >= start.getTime()).reduce((s, u) => s + u.cost, 0)
}
