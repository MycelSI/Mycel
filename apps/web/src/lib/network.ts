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
export const ON_ONION = location.hostname.endsWith('.onion')

export function netMode(): NetMode {
  if (ON_ONION) return 'direct'
  const v = localStorage.getItem(KEY)
  return v === 'nym' || v === 'direct' ? v : 'tor'
}

/** Change de réseau : la page est rechargée, pour qu'aucune requête ne passe par l'ancien. */
export function setNetMode(m: NetMode) {
  localStorage.setItem(KEY, m)
  location.reload()
}

type Snapshot = { mode: NetMode; state: NetState; error: string }
let snapshot: Snapshot = { mode: netMode(), state: 'off', error: '' }
const listeners = new Set<() => void>()

export function setNetState(state: NetState, error = '') {
  snapshot = { ...snapshot, state, error }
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
