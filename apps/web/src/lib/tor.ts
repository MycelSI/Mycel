// Tor dans la page (webtor, third_party/webtor-rs, corrigé par Mycel) : connexion au réseau Tor
// par un pont (un nœud Mycel s'il y en a en ligne, sinon le pont Snowflake du Tor Project),
// circuit à trois relais tirés par le navigateur, TLS jusqu'à la passerelle Mycel. La carte du réseau est servie par Mycel (/mycel/tor) mais vérifiée
// ici : signée par les autorités Tor, sinon refusée.
import { setNetState } from './network'

type Client = {
  waitForCircuit: () => Promise<unknown>
  requestStream: (
    method: string,
    url: string,
    headers: Record<string, string>,
    body: Uint8Array | undefined,
    onHead: (status: number, headers: [string, string][]) => void,
    onData: (chunk: Uint8Array) => void,
  ) => Promise<unknown>
}

const SNOWFLAKE = 'wss://snowflake.torproject.net/'
/** Ouverture du réseau Tor : au-delà, on le dit (en pratique : 3 à 10 s). */
const OPEN_TIMEOUT = 60_000
/** Un nœud Mycel qui ne répond pas dans ce délai est laissé pour le suivant (ou Snowflake). */
const NODE_TIMEOUT = 20_000
/** Mise en relation et connexion WebRTC : un peu plus longues qu'un nœud direct. */
const RTC_TIMEOUT = 45_000
/** Nœuds Mycel essayés avant de passer au pont Snowflake. */
const NODES_TRIED = 2
/** Délai pour recevoir le début d'une réponse. */
const HEAD_TIMEOUT = 60_000

function withTimeout<T>(p: Promise<T>, ms: number, message: string): Promise<T> {
  let timer = 0
  return Promise.race([
    p,
    new Promise<never>((_, reject) => {
      timer = window.setTimeout(() => reject(new Error(message)), ms)
    }),
  ]).finally(() => window.clearTimeout(timer))
}

/** Une `Response` construite à la main a une URL vide, et reqwest (le cœur Rust) refuse de la
 *  lire (« url parse », qui fait planter la page) : on lui donne celle de la requête. */
export function withUrl(res: Response, url: string): Response {
  Object.defineProperty(res, 'url', { value: url })
  return res
}

function errorMessage(e: unknown): string {
  if (e instanceof Error) return e.message
  if (e && typeof e === 'object' && 'message' in e) return String((e as { message: unknown }).message)
  return String(e)
}

/** `init()` de webtor installe ses journaux : une seule fois par page (sinon il plante). */
let webtorReady: Promise<typeof import('../tor/webtor_wasm.js')> | null = null
function loadWebtor() {
  webtorReady ??= (async () => {
    const { withRetries } = await import('./core')
    const tor = await import('../tor/webtor_wasm.js')
    const wasm = await import('../tor/webtor_wasm_bg.wasm?url')
    await withRetries(
      () => tor.default({ module_or_path: wasm.default }),
      (a, n) => setNetState('connecting', '', `The download was interrupted — retrying (${a}/${n})…`),
    )
    // Gestionnaire de panique, journaux limités aux avertissements, aléa vérifié.
    tor.init()
    tor.setConsensusUrl(`${location.origin}/mycel/tor`)
    return tor
  })()
  webtorReady.catch(() => (webtorReady = null))
  return webtorReady
}

/** Attend que Mycel serve la carte du réseau Tor (après une mise à jour du serveur, il lui faut
 *  quelques instants pour la reprendre). */
async function waitForDirectory() {
  const url = `${location.origin}/mycel/tor/consensus.txt.br`
  const until = Date.now() + 5 * 60_000
  for (;;) {
    const r = await fetch(url, { method: 'HEAD', cache: 'no-store' }).catch(() => null)
    if (r?.ok) return
    if (Date.now() > until) throw new Error('the Tor network map is not available')
    setNetState('connecting', '', 'Mycel is preparing the Tor network map (after an update, about a minute)…')
    await new Promise((res) => setTimeout(res, 4000))
  }
}

type NodeBridge = { url: string }
type Nodes = { direct: NodeBridge[]; rtc: boolean; stun: string | null }

/** Nœuds Mycel en ligne (même adresse que l'app : la requête ne passe pas par Tor, qui n'est
 *  pas encore ouvert) : quelques ponts directs tirés au hasard, et s'il y a des nœuds en mode
 *  WebRTC (joints par la mise en relation de Mycel, avec son serveur STUN). Un pont choisi à la
 *  main (essai d'un opérateur : localStorage « mycel.tor.bridge ») passe en premier. */
async function onlineNodes(): Promise<Nodes> {
  const forced: NodeBridge[] = []
  try {
    const f = JSON.parse(localStorage.getItem('mycel.tor.bridge') ?? 'null')
    if (f?.url) forced.push({ url: f.url })
  } catch {
    /* réglage illisible : ignoré */
  }
  const listed: { bridges?: NodeBridge[]; rtc?: unknown; stun?: unknown } = await fetch(
    `${location.origin}/mycel/nodes/bridges`,
    { cache: 'no-store' },
  )
    .then((r) => (r.ok ? r.json() : {}))
    .catch(() => ({}))
  const valid = (b: NodeBridge) => /^wss?:\/\/[^/]+\/tor$/.test(b.url)
  const stun = typeof listed.stun === 'string' && /^stuns?:[^\s]+$/.test(listed.stun) ? listed.stun : null
  return {
    direct: [...forced, ...((listed.bridges as NodeBridge[]) ?? [])].filter(valid),
    rtc: listed.rtc === true,
    stun,
  }
}

/** Télécharge et compile les deux WebAssembly (cœur, puis Tor) à l'avance, pendant que
 *  l'utilisateur se connecte : la connexion privée démarre ensuite sans attendre. Les erreurs
 *  sont ignorées ici (l'écran de connexion réessaie et les affiche). */
export function preloadTor() {
  import('./core')
    .then((m) => m.core())
    .then(() => loadWebtor())
    .catch(() => {})
}

export function torTransport() {
  let client: Promise<Client> | null = null

  const open = (): Promise<Client> => {
    client ??= (async () => {
      setNetState('connecting', '', 'Loading the private network…')
      try {
        // Le cœur d'abord : compiler les deux WebAssembly (3,6 et 5,4 Mo) en même temps fait
        // tomber la page sur une machine qui manque de mémoire.
        const { core, onCoreDownloadRetry } = await import('./core')
        onCoreDownloadRetry((a, n) => setNetState('connecting', '', `The download was interrupted — retrying (${a}/${n})…`))
        await core()
        const tor = await loadWebtor()
        await waitForDirectory()
        const connect = async (options: unknown, timeout: number) => {
          const c = (await withTimeout(
            new tor.TorClient(options as never) as unknown as Promise<Client>,
            timeout,
            'the Tor network did not answer',
          )) as Client
          // Le client se crée même si la connexion a échoué : on attend un vrai circuit.
          await withTimeout(c.waitForCircuit(), timeout, 'no Tor circuit could be built')
          return c
        }
        // Un nœud Mycel d'abord (pont tenu par la communauté), sinon le pont du Tor Project.
        const nodes = await onlineNodes()
        for (const b of nodes.direct.slice(0, NODES_TRIED)) {
          setNetState('connecting', '', 'Opening a circuit through a Mycel node and 3 Tor relays…')
          try {
            const c = await connect(tor.TorClientOptions.mycelNode(b.url), NODE_TIMEOUT)
            setNetState('ready')
            return c
          } catch {
            /* nœud injoignable : le suivant */
          }
        }
        // Puis un nœud en mode WebRTC (chez un mineur dont la box ne reçoit pas de connexions).
        if (nodes.rtc) {
          setNetState('connecting', '', 'Opening a circuit through a Mycel node (WebRTC) and 3 Tor relays…')
          try {
            const c = await connect(
              tor.TorClientOptions.mycelRtc(`${location.origin}/mycel/nodes/rtc/offer`, nodes.stun),
              RTC_TIMEOUT,
            )
            setNetState('ready')
            return c
          } catch {
            /* aucun nœud n'a répondu : le pont du Tor Project */
          }
        }
        setNetState('connecting', '', 'Checking the Tor network map and opening a circuit through 3 relays…')
        const c = await connect(new tor.TorClientOptions(SNOWFLAKE), OPEN_TIMEOUT)
        setNetState('ready')
        return c
      } catch (e) {
        // Un nouvel essai est possible (bouton « Retry »).
        client = null
        setNetState('failed', errorMessage(e))
        throw new Error(`Private network (Tor) unreachable: ${errorMessage(e)}`, { cause: e })
      }
    })()
    return client
  }

  /** `fetch` à travers Tor. La réponse est rendue dès ses en-têtes ; le corps suit en flux (les
   *  réponses du chat s'affichent au fil de l'eau). */
  const torFetch = async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const c = await open()
    const req = new Request(input, init)
    const headers: Record<string, string> = {}
    req.headers.forEach((v, k) => {
      // Pas de compression : la page lit le corps tel quel.
      if (k !== 'accept-encoding') headers[k] = v
    })
    const safe = req.method === 'GET' || req.method === 'HEAD'
    const body = safe ? undefined : new Uint8Array(await req.arrayBuffer())

    // Un flux Tor est parfois refusé par la sortie : une lecture est renvoyée sans risque. Un
    // envoi (POST) ne l'est pas, il pourrait être compté deux fois.
    for (let attempt = 0; ; attempt++) {
      try {
        return await once(c, req, headers, body)
      } catch (e) {
        if (!safe || attempt >= 1) throw e
      }
    }
  }

  const once = (
    c: Client,
    req: Request,
    headers: Record<string, string>,
    body: Uint8Array | undefined,
  ): Promise<Response> =>
    withTimeout(
      new Promise<Response>((resolve, reject) => {
        let controller!: ReadableStreamDefaultController<Uint8Array>
        const stream = new ReadableStream<Uint8Array>({ start: (ctl) => void (controller = ctl) })
        let headed = false
        c.requestStream(
          req.method,
          req.url,
          headers,
          body,
          (status, list) => {
            headed = true
            const noBody = [101, 204, 205, 304].includes(status) || req.method === 'HEAD'
            resolve(withUrl(new Response(noBody ? null : stream, { status, headers: new Headers(list) }), req.url))
          },
          (chunk) => controller.enqueue(chunk),
        )
          .then(() => {
            controller.close()
            if (!headed) reject(new Error('Private network (Tor): empty response'))
          })
          .catch((e: unknown) => {
            const err = new Error(`Private network (Tor): ${errorMessage(e)}`, { cause: e })
            if (headed) controller.error(err)
            else reject(err)
          })
      }),
      HEAD_TIMEOUT,
      'Private network (Tor): no answer',
    )

  return { open, fetch: torFetch }
}
