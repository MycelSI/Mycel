// Session : le secret (signature du wallet ou phrase de 12 mots) et les comptes qui en
// dérivent. Le compte qui paie (« pay ») n'est jamais celui qui discute (« chat »).
import { core } from './core'

export type SessionKind = 'wallet' | 'phrase'

export type Session = {
  kind: SessionKind
  /** Signature du wallet (hex) ou phrase de 12 mots : c'est la clé de tous les comptes. */
  secret: string
  /** Numéro de l'identité de discussion (on en change pour repartir sans lien). */
  chatIndex: number
  /** Nom du wallet, pour l'affichage. */
  walletName?: string
  /** Adresse du wallet : gardée ici pour l'affichage et la recharge en un clic, jamais envoyée
   *  à la passerelle. */
  address?: string
}

export type Accounts = { pay: string; chat: string }

const KEY = 'mycel.session'

export function loadSession(): Session | null {
  try {
    const s = JSON.parse(localStorage.getItem(KEY) ?? 'null')
    return s && typeof s.secret === 'string' ? s : null
  } catch {
    return null
  }
}

export function saveSession(s: Session) {
  localStorage.setItem(KEY, JSON.stringify(s))
}

export function clearSession() {
  localStorage.removeItem(KEY)
}

export async function accountsOf(s: Session): Promise<Accounts> {
  const m = await core()
  const derive = (purpose: string, i: number) =>
    s.kind === 'wallet' ? m.deriveAccountFromSignature(s.secret, purpose, i) : m.deriveAccount(s.secret, purpose, i)
  return { pay: derive('pay', 0), chat: derive('chat', s.chatIndex) }
}

/** Clé AES-GCM des données locales, tirée du secret : sans le wallet ou la phrase, les données
 *  enregistrées dans ce navigateur ne se lisent pas. */
async function localKey(secret: string): Promise<CryptoKey> {
  const material = await crypto.subtle.importKey('raw', new TextEncoder().encode(secret), 'HKDF', false, [
    'deriveKey',
  ])
  return crypto.subtle.deriveKey(
    { name: 'HKDF', hash: 'SHA-256', salt: new TextEncoder().encode('mycel-local-v1'), info: new Uint8Array() },
    material,
    { name: 'AES-GCM', length: 256 },
    false,
    ['encrypt', 'decrypt'],
  )
}

function b64(bytes: Uint8Array) {
  let s = ''
  bytes.forEach((b) => (s += String.fromCharCode(b)))
  return btoa(s)
}

function unb64(s: string) {
  return Uint8Array.from(atob(s), (c) => c.charCodeAt(0))
}

async function storeName(secret: string) {
  const h = await crypto.subtle.digest('SHA-256', new TextEncoder().encode('mycel-local-name/' + secret))
  return 'mycel.data.' + b64(new Uint8Array(h).slice(0, 9)).replace(/[+/=]/g, '')
}

/** Lit les données locales chiffrées (historique, usage, réglages). */
export async function loadLocal<T>(secret: string, fallback: T): Promise<T> {
  const raw = localStorage.getItem(await storeName(secret))
  if (!raw) return fallback
  try {
    const { iv, ct } = JSON.parse(raw)
    const pt = await crypto.subtle.decrypt({ name: 'AES-GCM', iv: unb64(iv) }, await localKey(secret), unb64(ct))
    return { ...fallback, ...JSON.parse(new TextDecoder().decode(pt)) }
  } catch {
    return fallback
  }
}

export async function saveLocal(secret: string, data: unknown) {
  const iv = crypto.getRandomValues(new Uint8Array(12))
  const ct = await crypto.subtle.encrypt(
    { name: 'AES-GCM', iv },
    await localKey(secret),
    new TextEncoder().encode(JSON.stringify(data)),
  )
  localStorage.setItem(await storeName(secret), JSON.stringify({ iv: b64(iv), ct: b64(new Uint8Array(ct)) }))
}

export async function wipeLocal(secret: string) {
  localStorage.removeItem(await storeName(secret))
  localStorage.removeItem((await storeName(secret)) + ':transfers')
}

/** Données locales à part, chiffrées comme les autres, écrites tout de suite (sans délai) :
 *  pour ce qui doit être sur le disque avant une requête (secrets d'un retrait de crédits). */
export async function loadSlot<T>(secret: string, slot: string, fallback: T): Promise<T> {
  const raw = localStorage.getItem((await storeName(secret)) + ':' + slot)
  if (!raw) return fallback
  try {
    const { iv, ct } = JSON.parse(raw)
    const pt = await crypto.subtle.decrypt({ name: 'AES-GCM', iv: unb64(iv) }, await localKey(secret), unb64(ct))
    return JSON.parse(new TextDecoder().decode(pt))
  } catch {
    return fallback
  }
}

export async function saveSlot(secret: string, slot: string, data: unknown) {
  const iv = crypto.getRandomValues(new Uint8Array(12))
  const ct = await crypto.subtle.encrypt(
    { name: 'AES-GCM', iv },
    await localKey(secret),
    new TextEncoder().encode(JSON.stringify(data)),
  )
  localStorage.setItem((await storeName(secret)) + ':' + slot, JSON.stringify({ iv: b64(iv), ct: b64(new Uint8Array(ct)) }))
}
