// Réseau privé : toutes les requêtes vers l'extérieur (passerelle Mycel, Phala, NVIDIA, Chutes)
// passent par le mixnet Nym. Le serveur d'en face ne voit plus l'adresse IP de l'utilisateur, et
// le nœud qui voit l'IP ne voit pas la destination. Le TLS se termine dans le WebAssembly de Nym :
// la sortie du mixnet ne voit que du chiffré.
//
// Le cœur Rust (reqwest) et le reste de l'app appellent `fetch` : on le remplace une fois, au
// démarrage. Les fichiers de l'app elle-même (même origine) restent en direct.
//
// Jamais de repli silencieux : en mode Nym, si le mixnet ne répond pas, la requête échoue.

export type NetMode = 'nym' | 'direct'
export type NetState = 'off' | 'connecting' | 'ready' | 'failed'

const KEY = 'mycel.net'

/** Nym est expérimental : seulement si l'utilisateur l'a choisi, et jamais en .onion (Tor
 *  cache déjà l'adresse IP). */
export function netMode(): NetMode {
  return localStorage.getItem(KEY) === 'nym' && !location.hostname.endsWith('.onion') ? 'nym' : 'direct'
}

/** Change de réseau : la page est rechargée, pour qu'aucune requête ne passe par l'ancien. */
export function setNetMode(m: NetMode) {
  localStorage.setItem(KEY, m)
  location.reload()
}

let state: NetState = 'off'
let error = ''
const listeners = new Set<() => void>()
function set(s: NetState, e = '') {
  state = s
  error = e
  listeners.forEach((l) => l())
}

export function netState() {
  return { mode: netMode(), state, error }
}

export function onNetState(l: () => void) {
  listeners.add(l)
  return () => {
    listeners.delete(l)
  }
}

type MixFetch = (url: string, init?: RequestInit) => Promise<Response>
let tunnel: Promise<MixFetch> | null = null
/** `fetch` d'origine du navigateur : sert seulement à lire l'annuaire public de Nym. */
let directFetch: typeof fetch = (...a) => window.fetch(...a)

const NYM_API = 'https://validator.nymtech.net/api'

type Skimmed = {
  ed25519_identity_pubkey: string
  ip_addresses: string[]
  role: string
  performance: string
  entry: { hostname: string | null; wss_port: number | null } | null
}
type Described = {
  description: {
    host_information: { ip_address: string[]; keys: { ed25519: string } }
    declared_role: { exit_ipr: boolean }
    auxiliary_details: { location: string | null }
    ip_packet_router: { address: string } | null
  }
}

function randomOf<T>(list: T[]): T {
  const n = crypto.getRandomValues(new Uint32Array(1))[0]
  return list[n % list.length]
}

/** Préfixe réseau d'une adresse IPv4 (/16) : deux nœuds dans le même /16 sont sans doute chez
 *  le même hébergeur. */
function net16(ip: string) {
  return ip.includes('.') ? ip.split('.').slice(0, 2).join('.') : ip.split(':').slice(0, 3).join(':')
}

/** Entrée et sortie du mixnet choisies par nous : le SDK, laissé seul, prend volontiers la sortie
 *  hébergée sur la passerelle d'entrée. Cette machine verrait alors à la fois l'IP de
 *  l'utilisateur et la destination. Ici, l'entrée et la sortie sont deux machines actives et
 *  fiables, dans deux pays et deux réseaux différents, tirées au hasard. */
export async function pickRoute(direct: typeof fetch): Promise<{ preferredGateway: string; preferredIpr: string }> {
  const [skimmed, described] = await Promise.all([
    direct(`${NYM_API}/v2/unstable/nym-nodes/skimmed/entry-gateways?page=0`).then((r) => r.json()),
    direct(`${NYM_API}/v2/nym-nodes/described?page=0`).then((r) => r.json()),
  ])
  const good = new Map<string, Skimmed>()
  for (const n of (skimmed.nodes?.data ?? []) as Skimmed[]) {
    if (n.role !== 'Inactive' && Number(n.performance) >= 0.95) good.set(n.ed25519_identity_pubkey, n)
  }
  const entries = [...good.values()].filter((n) => n.entry?.hostname && n.entry.wss_port)
  const all = ((described.data ?? []) as Described[]).map((d) => d.description)
  const location = new Map(all.map((d) => [d.host_information.keys.ed25519, d.auxiliary_details.location]))
  const exits = all
    .filter((d) => d.declared_role.exit_ipr && d.ip_packet_router?.address && good.has(d.host_information.keys.ed25519))
  if (entries.length === 0 || exits.length === 0) throw new Error('no usable mixnet nodes')
  const entry = randomOf(entries)
  const entryNets = new Set(entry.ip_addresses.map(net16))
  const entryCountry = location.get(entry.ed25519_identity_pubkey) ?? null
  const far = exits.filter(
    (d) =>
      d.host_information.keys.ed25519 !== entry.ed25519_identity_pubkey &&
      !d.host_information.ip_address.some((ip) => entryNets.has(net16(ip))) &&
      (entryCountry === null || d.auxiliary_details.location !== entryCountry),
  )
  if (far.length === 0) throw new Error('no exit far enough from the entry')
  return { preferredGateway: entry.ed25519_identity_pubkey, preferredIpr: randomOf(far).ip_packet_router!.address }
}

/** Ouvre le tunnel une seule fois (le module Nym, ~18 Mo, n'est chargé qu'ici). */
function openTunnel(): Promise<MixFetch> {
  tunnel ??= (async () => {
    set('connecting')
    try {
      const nym = await import('@nymproject/mix-fetch')
      // Certaines sorties du mixnet ne répondent pas : on en essaie plusieurs, sans attendre
      // trop longtemps chacune (mesuré le 2 déc. 2026 : tunnel prêt en 10 à 13 s).
      const route = await pickRoute(directFetch)
      // Le tunnel peut rester bloqué bien au-delà de ces délais : on abandonne au bout d'une
      // minute (un nouvel essai demande de recharger la page, le tunnel ne s'ouvre qu'une fois).
      let timer = 0
      await Promise.race([
        nym.setupMixTunnel({ clientId: 'mycel-app', ...route, iprAttemptTimeoutMs: 30_000, iprMaxAttempts: 1 }),
        new Promise<never>((_, reject) => {
          timer = window.setTimeout(() => reject(new Error('mixnet connection timed out')), 60_000)
        }),
      ]).finally(() => window.clearTimeout(timer))
      set('ready')
      return nym.mixFetch
    } catch (e) {
      tunnel = null
      set('failed', e instanceof Error ? e.message : String(e))
      throw new Error('Private network (Nym) unreachable. Try again, or switch network in Settings.')
    }
  })()
  return tunnel
}

/** Requête via le mixnet. `reqwest` passe un objet `Request` : on le remet à plat (méthode,
 *  en-têtes, corps en texte), seule forme que le worker de Nym sait recevoir. */
async function viaNym(input: RequestInfo | URL, init?: RequestInit): Promise<Response> {
  const mixFetch = await openTunnel()
  const req = new Request(input, init)
  const headers: Record<string, string> = {}
  req.headers.forEach((v, k) => {
    // Pas de compression : le WebAssembly de Nym ne sait pas décompresser.
    if (k !== 'accept-encoding') headers[k] = v
  })
  const safe = req.method === 'GET' || req.method === 'HEAD'
  const body = safe ? undefined : await req.text()
  // Une requête se perd parfois dans le mixnet : une lecture est renvoyée sans risque. Un envoi
  // (POST) ne l'est pas, il pourrait être compté deux fois.
  for (let attempt = 0; ; attempt++) {
    const t = performance.now()
    try {
      // mixFetch n'a pas de délai maximum : une requête perdue attendrait sans fin.
      let timer = 0
      const res = await Promise.race([
        mixFetch(req.url, { method: req.method, headers, body }),
        new Promise<never>((_, reject) => {
          timer = window.setTimeout(() => reject(new Error('no answer through the mixnet')), safe ? 45_000 : 120_000)
        }),
      ]).finally(() => window.clearTimeout(timer))
      stats.push({ ms: performance.now() - t, ok: true })
      return res
    } catch (e) {
      stats.push({ ms: performance.now() - t, ok: false })
      if (safe && attempt < 2) continue
      throw new Error(`Private network (Nym): ${e instanceof Error ? e.message : String(e)}`, { cause: e })
    }
  }
}

/** Durée des dernières requêtes via le mixnet (affichée dans les réglages). */
export const stats: { ms: number; ok: boolean }[] = []

/** À appeler avant tout le reste. En mode Nym, `fetch` vers l'extérieur passe par le mixnet,
 *  et le tunnel s'ouvre tout de suite (la connexion prend quelques secondes). */
export function installNetwork() {
  if (netMode() !== 'nym') return
  const direct = window.fetch.bind(window)
  directFetch = direct
  window.fetch = (input: RequestInfo | URL, init?: RequestInit) => {
    const url = input instanceof Request ? input.url : String(input)
    if (new URL(url, location.href).origin === location.origin) return direct(input, init)
    return viaNym(input, init)
  }
  openTunnel().catch(() => {})
}
