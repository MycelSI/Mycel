import { API_URL, PageHead } from '../components/parts'
import { Link, useTitle } from '../router'

function Code({ children }: { children: string }) {
  return (
    <pre className="mt-4 overflow-x-auto rounded-xl border border-rule bg-deep px-5 py-4 font-mono text-[13px] leading-relaxed text-mute">
      <code>{children}</code>
    </pre>
  )
}

type Route = [method: string, path: string, what: string]

function Routes({ title, note, routes }: { title: string; note: string; routes: Route[] }) {
  return (
    <div className="mt-12">
      <h3 className="text-lg font-medium">{title}</h3>
      <p className="mt-2 max-w-2xl text-[15px] text-mute">{note}</p>
      <div className="mt-5 overflow-hidden rounded-xl border border-rule">
        {routes.map(([m, p, w]) => (
          <div key={m + p} className="grid gap-1 border-b border-rule/70 px-5 py-3.5 last:border-0 sm:grid-cols-[64px_340px_1fr] sm:gap-4">
            <span className="font-mono text-[12px] text-mint">{m}</span>
            <span className="font-mono text-[13px] text-ink">{p}</span>
            <span className="text-[14px] text-mute">{w}</span>
          </div>
        ))}
      </div>
    </div>
  )
}

export default function Api() {
  useTitle('API')
  return (
    <>
      <PageHead label="Product · API" title="Encrypted inference, from your own code.">
        <p>
          Mycel’s API serves the same models as the app, with the same guarantee: requests are
          encrypted before they leave your machine, for an enclave your client has just verified.
        </p>
      </PageHead>

      <div className="mx-auto max-w-6xl px-6">
        <div className="rounded-xl border border-slate/60 bg-slate-dim/30 px-5 py-4 text-[15px] leading-relaxed text-mute">
          <strong className="font-medium text-ink">Developer preview.</strong> Because encryption
          happens on the client, you can’t talk to the API with a plain HTTP library: you need
          Mycel’s client, which does the attestation checks and the encryption for you. Today that
          is the Rust library and command-line tool; a JavaScript/WebAssembly SDK built from the same
          code is in progress. Both will be published with the source.
        </div>

        <h2 className="mt-16 text-2xl font-medium tracking-tight">Base URL</h2>
        <Code>{API_URL}</Code>

        <h2 className="mt-16 text-2xl font-medium tracking-tight">Authentication</h2>
        <p className="mt-4 max-w-2xl text-[16px] leading-relaxed text-mute">
          An account is a random secret you generate yourself (32 to 256 characters), sent as a
          bearer token. There is nothing to register: the account exists from its first credit. The
          server stores only a SHA-256 fingerprint of it.
        </p>
        <Code>{`TOKEN=$(openssl rand -hex 32)
curl -H "Authorization: Bearer $TOKEN" ${API_URL}/mycel/usage`}</Code>

        <h2 className="mt-16 text-2xl font-medium tracking-tight">Quick start with the CLI</h2>
        <Code>{`export MYCEL_GATEWAY_URL=${API_URL}
export MYCEL_TOKEN=<your secret>

mycel models                                        # models running in enclaves
mycel attest moonshotai/Kimi-K2.6-TEE               # verify every machine serving it
mycel chat moonshotai/Kimi-K2.6-TEE "Hello"         # encrypted, streamed back
mycel topup monero:xmr 20                           # pay; credited after confirmation
mycel credits withdraw 20 && mycel credits redeem   # move funds to an unlinked account`}</Code>

        <h2 className="mt-16 text-2xl font-medium tracking-tight">Endpoints</h2>
        <Routes
          title="Public"
          note="No account needed."
          routes={[
            ['GET', '/mycel/models', 'Models running in enclaves, context sizes, prices per million tokens.'],
            ['GET', '/mycel/deposit/info', 'Accepted payment methods and limits.'],
            ['GET', '/mycel/credits/keys', 'Anonymous-credit signing keys and their published fingerprint.'],
            ['GET', '/health', 'Liveness.'],
          ]}
        />
        <Routes
          title="Account"
          note="Bearer token. The account is created by its first credit."
          routes={[
            ['GET', '/mycel/usage', 'Balance and usage totals.'],
            ['POST', '/mycel/deposit/quote', 'One-time deposit address and exact amount for a top-up.'],
            ['GET', '/mycel/deposit/quote/{id}', 'Whether that deposit has been credited.'],
            ['POST', '/mycel/credits/issue', 'Turn balance into blind-signed anonymous credits.'],
            ['POST', '/mycel/credits/redeem', 'Deposit credits on any account, including a new one.'],
          ]}
        />
        <Routes
          title="Encrypted inference"
          note="Used by the client library. Bodies are encrypted end to end; the relay only forwards them."
          routes={[
            ['GET', '/mycel/attestation/{chute}', 'Shared hardware proof for a model, kept fresh with drand.'],
            ['GET', '/e2e/instances/{chute}', 'Machines serving a model, their public keys and nonces.'],
            ['POST', '/mycel/nras/gpu', 'Relay to NVIDIA’s GPU attestation: NVIDIA doesn’t see who verifies what.'],
            ['POST', '/e2e/invoke', 'An encrypted request; the encrypted answer streams back.'],
          ]}
        />

        <h2 className="mt-16 text-2xl font-medium tracking-tight">Pricing</h2>
        <p className="mt-4 max-w-2xl text-[16px] leading-relaxed text-mute">
          Prepaid, per token, in US dollars. Each answer ends with your remaining balance, so a client
          can top up automatically before it runs out.{' '}
          <Link href="/models" className="text-ink underline decoration-faint underline-offset-4 hover:decoration-mint">
            Prices per model
          </Link>
          .
        </p>
      </div>
    </>
  )
}
