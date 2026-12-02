// Réseau de l'application : par où passent les requêtes vers l'extérieur (passerelle Mycel, et
// au besoin Phala, NVIDIA, Chutes).
//
// - Tor (par défaut) : un client Tor dans la page (webtor). Mycel ne voit qu'une sortie Tor,
//   jamais l'adresse IP de l'utilisateur. Le TLS se termine dans la page.
// - Nym (expérimental) : le mixnet Nym, lent et peu fiable pour l'instant.
// - Direct : connexion normale. Mycel ne garde pas l'adresse IP, mais la voit.
//
// Ouverte depuis l'adresse .onion, l'app est déjà dans Tor : connexion directe.
// Le cœur Rust (reqwest) et le reste de l'app appellent `fetch` : on le remplace une fois, au
// démarrage. Les fichiers de l'app elle-même (même origine) restent en direct.
// Jamais de repli silencieux : si le réseau privé ne répond pas, la requête échoue et l'app le dit.

import { useSyncExternalStore } from 'react'

export type NetMode = 'tor' | 'nym' | 'direct'
export type NetState = 'off' | 'connecting' | 'ready' | 'failed'

const KEY = 'mycel.net'
/** Connexion directe pour cet onglet seulement (« Continue without Tor ») : le choix enregistré
 *  ne change pas, la prochaine ouverture repasse par Tor. */
const ONCE_KEY = 'mycel.net.once'
export const ON_ONION = location.hostname.endsWith('.onion')

/** Tor dès l'entrée dans l'app, toujours : la connexion directe n'est jamais enregistrée, seulement
 *  choisie pour un onglet (« Continue without Tor »). Un ancien choix « direct » est effacé. */
export function netMode(): NetMode {
  if (ON_ONION) return 'direct'
  if (sessionStorage.getItem(ONCE_KEY) === 'direct') return 'direct'
  return savedNetMode()
}

/** Le réseau enregistré : Tor, ou Nym s'il a été choisi (expérimental). */
export function savedNetMode(): NetMode {
  if (localStorage.getItem(KEY) === 'direct') localStorage.removeItem(KEY)
  return localStorage.getItem(KEY) === 'nym' ? 'nym' : 'tor'
}

/** Cet onglet passe en direct malgré le choix enregistré. */
export function directThisTab(): boolean {
  return !ON_ONION && sessionStorage.getItem(ONCE_KEY) === 'direct'
}

/** Change de réseau : la page est rechargée, pour qu'aucune requête ne passe par l'ancien. Le
 *  direct ne vaut que pour l'onglet. */
export function setNetMode(m: NetMode) {
  if (m === 'direct') return continueDirectThisTab()
  if (m === 'nym') localStorage.setItem(KEY, 'nym')
  else localStorage.removeItem(KEY)
  sessionStorage.removeItem(ONCE_KEY)
  location.reload()
}

/** Continue sans Tor pour cet onglet (plus rapide, moins privé : Mycel voit l'adresse IP). */
export function continueDirectThisTab() {
  sessionStorage.setItem(ONCE_KEY, 'direct')
  location.reload()
}

/** Revient au réseau enregistré dans cet onglet. */
export function backToSavedNetwork() {
  sessionStorage.removeItem(ONCE_KEY)
  location.reload()
}

type Snapshot = { mode: NetMode; state: NetState; error: string; step: string }
let snapshot: Snapshot = { mode: netMode(), state: 'off', error: '', step: '' }
const listeners = new Set<() => void>()

/** `step` : l'étape en cours, affichée pendant la connexion. */
export function setNetState(state: NetState, error = '', step = '') {
  snapshot = { ...snapshot, state, error, step }
  listeners.forEach((l) => l())
}

export function netState(): Snapshot {
  return snapshot
}

export function onNetState(l: () => void) {
  listeners.add(l)
  return () => {
    listeners.delete(l)
  }
}

/** État du réseau privé, pour l'affichage. */
export function useNet(): Snapshot {
  return useSyncExternalStore(onNetState, netState)
}

type Transport = {
  open: () => Promise<unknown>
  fetch: (input: RequestInfo | URL, init?: RequestInit) => Promise<Response>
}
let transport: Promise<Transport> | null = null

/** Relance la connexion au réseau privé après un échec (bouton « Retry »). */
export function retryNetwork() {
  transport?.then((t) => t.open()).catch(() => {})
}

/** À appeler avant tout le reste. */
export function installNetwork() {
  const mode = netMode()
  if (mode === 'direct') return
  const direct = window.fetch.bind(window)
  transport =
    mode === 'tor'
      ? import('./tor').then((m) => m.torTransport())
      : import('./nym').then((m) => m.nymTransport(direct))
  window.fetch = (input: RequestInfo | URL, init?: RequestInit) => {
    const url = input instanceof Request ? input.url : String(input)
    if (new URL(url, location.href).origin === location.origin) return direct(input, init)
    return transport!.then((t) => t.fetch(input, init))
  }
  // La connexion prend quelques secondes : elle commence tout de suite.
  transport.then((t) => t.open()).catch(() => {})
}
