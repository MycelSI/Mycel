// Le cœur Rust (WebAssembly) : vérification des enclaves, chiffrement, comptes, crédits.
import init, * as mycel from '../wasm/mycel_web'
import wasmUrl from '../wasm/mycel_web_bg.wasm?url'

/** Ouverte depuis l'adresse .onion, l'app appelle l'API à la même adresse : tout reste dans
 *  Tor, sans nœud de sortie. */
export const ON_ONION = location.hostname.endsWith('.onion')
export const API_URL = ON_ONION ? location.origin : 'https://api.mycels.xyz'
export const SITE_URL = 'https://mycels.xyz'
/** Adresse .onion de Mycel (application et API). Vide tant que le service Tor n'est pas en ligne. */
export const ONION_URL: string = 'http://zdjlskqf2jnzysmgl7up5epwsuomd7tfmneabri73zfx6mrlbudy2bad.onion'
/** Empreinte publiée des clés des crédits anonymes (README du dépôt). */
export const CREDIT_KEYS_FINGERPRINT = '8f2b1eb3c205c6f566c0ef136fd7e3fcd04bb9c885dd438b34f51e9c62b5632d'

/** Télécharge et compile un WebAssembly ; si la connexion coupe en route (VPN, réseau mobile),
 *  nouvel essai après une courte pause. `onRetry` reçoit le numéro de l'essai suivant. */
export async function withRetries<T>(load: () => Promise<T>, onRetry?: (attempt: number, of: number) => void, tries = 4): Promise<T> {
  for (let attempt = 1; ; attempt++) {
    try {
      return await load()
    } catch (e) {
      if (attempt >= tries) throw e
      onRetry?.(attempt + 1, tries)
      await new Promise((r) => setTimeout(r, 1500 * attempt))
    }
  }
}

let ready: Promise<typeof mycel> | null = null
let onCoreRetry: ((attempt: number, of: number) => void) | undefined

/** Message à afficher pendant les nouveaux essais (écran de connexion). */
export function onCoreDownloadRetry(f: (attempt: number, of: number) => void) {
  onCoreRetry = f
}

export function core(): Promise<typeof mycel> {
  ready ??= withRetries(() => init({ module_or_path: wasmUrl }), (a, n) => onCoreRetry?.(a, n)).then(() => mycel)
  // Un échec n'est pas gardé : le prochain appel (bouton « Retry ») télécharge de nouveau.
  ready.catch(() => (ready = null))
  return ready
}

export type Client = mycel.MycelClient

export async function client(token: string): Promise<Client> {
  const m = await core()
  return new m.MycelClient(API_URL, token)
}

/** Texte brut d'une erreur : `Error`, erreur de wallet (objet `{code, message}`), ou autre. */
function rawText(e: unknown): string {
  if (e instanceof Error) return e.message
  if (typeof e === 'string') return e
  if (e && typeof e === 'object') {
    const o = e as { message?: unknown; error?: { message?: unknown }; data?: { message?: unknown } }
    const m = o.message ?? o.error?.message ?? o.data?.message
    if (typeof m === 'string') return m
    try {
      return JSON.stringify(e)
    } catch {
      /* objet circulaire */
    }
  }
  return String(e)
}

/** Vrai si l'utilisateur a refusé ou fermé la demande dans son wallet (EIP-1193 : 4001). */
export function isRejection(e: unknown): boolean {
  const code = (e as { code?: unknown } | null)?.code
  if (code === 4001 || code === 'ACTION_REJECTED') return true
  return /user (rejected|denied|cancel)|rejected the request|request rejected|denied|cancell?ed/i.test(rawText(e))
}

// Erreurs du cœur (en français dans la CLI) traduites pour l'app.
const coreMessages: [RegExp, string][] = [
  [/aucune instance attestée disponible/i, 'No verified machine is available for this model right now. Try again in a moment or pick another model.'],
  [/attestation refusée/i, 'The machine failed verification, so nothing was sent. Try again in a moment.'],
  [/requête HTTP|error sending request|Failed to fetch|NetworkError/i, 'Network error: check your connection and try again.'],
  [/introuvable/i, 'This model is not available right now.'],
  [/chiffrement/i, 'Encryption error: nothing was sent.'],
  [/réponse interrompue/i, 'The connection dropped before the answer was complete. Try again.'],
  [/erreur de l'instance/i, 'The machine running the model failed. Try again in a moment.'],
]

/** Message lisible, en anglais : détail renvoyé par la passerelle, sinon erreur connue du
 *  cœur, sinon le texte brut. */
export function errorText(e: unknown): string {
  if (isRejection(e)) return 'Cancelled in your wallet.'
  const raw = rawText(e)
  const detail = raw.match(/"detail":"([^"]+)"/)?.[1]
  if (detail) return detail.charAt(0).toUpperCase() + detail.slice(1) + (/[.!?]$/.test(detail) ? '' : '.')
  for (const [re, text] of coreMessages) if (re.test(raw)) return text
  return raw
}

export function errorStatus(e: unknown): number | undefined {
  const m = rawText(e).match(/réponse (\d{3})/)
  return m ? Number(m[1]) : undefined
}
