// Tor dans la page (webtor, third_party/webtor-rs, corrigé par Mycel) : connexion au réseau Tor
// par un pont Snowflake du Tor Project, circuit à trois relais tirés par le navigateur, TLS
// jusqu'à la passerelle Mycel. La carte du réseau vient du pont lui-même, par Tor : aucun serveur
// de Mycel n'intervient (il verrait l'adresse IP). Elle est vérifiée ici (signée par les autorités
// Tor) et gardée dans le navigateur pour les visites suivantes, puis revérifiée à chaque fois.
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
/** Ouverture du réseau Tor : au-delà, on le dit (en pratique : quelques secondes avec la carte
 *  gardée, une vingtaine à la première visite, le temps de la télécharger par le pont). */
const OPEN_TIMEOUT = 150_000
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
    const tor = await import('../tor/webtor_wasm.js')
    const wasm = await import('../tor/webtor_wasm_bg.wasm?url')
    await tor.default({ module_or_path: wasm.default })
    // Gestionnaire de panique, journaux limités aux avertissements, aléa vérifié.
    tor.init()
    return tor
  })()
  webtorReady.catch(() => (webtorReady = null))
  return webtorReady
}

/** Carte du réseau Tor gardée dans le navigateur (vérifiée de nouveau à chaque chargement). */
const DIR_CACHE = 'mycel-tor'
const DIR_KEY = '/mycel-tor-directory'

async function loadSavedDirectory(tor: typeof import('../tor/webtor_wasm.js')): Promise<boolean> {
  try {
    const r = await (await caches.open(DIR_CACHE)).match(DIR_KEY)
    return r ? tor.importDirectory(new Uint8Array(await r.arrayBuffer())) : false
  } catch {
    return false
  }
}

async function saveDirectory(tor: typeof import('../tor/webtor_wasm.js')) {
  try {
    const bytes = tor.exportDirectory()
    if (bytes) await (await caches.open(DIR_CACHE)).put(DIR_KEY, new Response(new Blob([new Uint8Array(bytes)])))
  } catch {
    /* pas de cache : la carte sera retéléchargée la prochaine fois */
  }
}

export function torTransport() {
  let client: Promise<Client> | null = null

  const open = (): Promise<Client> => {
    client ??= (async () => {
      setNetState('connecting', '', 'Loading the private network…')
      try {
        // Le cœur d'abord : compiler les deux WebAssembly (3,6 et 5,4 Mo) en même temps fait
        // tomber la page sur une machine qui manque de mémoire.
        await (await import('./core')).core()
        const tor = await loadWebtor()
        const saved = await loadSavedDirectory(tor)
        setNetState(
          'connecting',
          '',
          saved
            ? 'Checking the Tor network map and opening a circuit through 3 relays…'
            : 'Downloading the Tor network map through Tor (first visit: up to a minute)…',
        )
        const c = (await withTimeout(
          new tor.TorClient(new tor.TorClientOptions(SNOWFLAKE)) as unknown as Promise<Client>,
          OPEN_TIMEOUT,
          'the Tor network did not answer',
        )) as Client
        // Le client se crée même si la connexion a échoué : on attend un vrai circuit.
        await withTimeout(c.waitForCircuit(), OPEN_TIMEOUT, 'no Tor circuit could be built')
        setNetState('ready')
        void saveDirectory(tor)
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
