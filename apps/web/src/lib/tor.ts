// Tor dans la page (webtor, third_party/webtor-rs, corrigé par Mycel) : connexion au réseau Tor
// par un pont Snowflake du Tor Project, circuit à trois relais tirés par le navigateur, TLS
// jusqu'à la passerelle Mycel. La carte du réseau est servie par Mycel (/mycel/tor) mais vérifiée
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
        await waitForDirectory()
        setNetState('connecting', '', 'Checking the Tor network map and opening a circuit through 3 relays…')
        const c = (await withTimeout(
          new tor.TorClient(new tor.TorClientOptions(SNOWFLAKE)) as unknown as Promise<Client>,
          OPEN_TIMEOUT,
          'the Tor network did not answer',
        )) as Client
        // Le client se crée même si la connexion a échoué : on attend un vrai circuit.
        await withTimeout(c.waitForCircuit(), OPEN_TIMEOUT, 'no Tor circuit could be built')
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
