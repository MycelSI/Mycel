import { useEffect, useState } from 'react'
import { API_URL, PageHead } from '../components/parts'
import { Link, useTitle } from '../router'

/** Empreinte publiée des clés des crédits anonymes (voir README du dépôt). */
export const CREDIT_KEYS_FINGERPRINT = '8f2b1eb3c205c6f566c0ef136fd7e3fcd04bb9c885dd438b34f51e9c62b5632d'

export function About() {
  useTitle('About')
  return (
    <>
      <PageHead label="Company · About" title="An AI you can talk to without being overheard.">
        <p>
          People ask AI about their health, their money, their relationships and their work. Today
          almost all of it is stored, read and reused by whoever runs the service. Mycel exists so
          that it doesn’t have to be.
        </p>
      </PageHead>
      <div className="prose-mycel mx-auto max-w-[720px] px-6">
        <h2>What we believe</h2>
        <ul>
          <li>
            <strong>Unreadable beats “we promise”.</strong> We don’t ask you to trust our policy: the
            system is built so that we can’t read your conversations.
          </li>
          <li>
            <strong>Verify, then trust.</strong> Your device checks the hardware and software at the
            other end before it sends anything.
          </li>
          <li>
            <strong>Say what isn’t hidden.</strong> We publish what Mycel can still see, and what we
            are doing about it.
          </li>
          <li>
            <strong>No identity needed.</strong> No email, no phone, no card. An account is a secret
            you hold.
          </li>
        </ul>
        <h2>How it is built</h2>
        <p>
          Models run on confidential GPUs provided by Chutes, inside Intel TDX enclaves with NVIDIA
          GPUs in confidential mode. Mycel runs the relay between you and those machines, the
          verification and encryption on your device, and payments in crypto, including private
          coins and anonymous credits.
        </p>
        <h2>Where it is going</h2>
        <p>
          The web app with Tor built in is live. Next: a network of community-run nodes that become the
          doors into Mycel and share in the revenue, then images, voice and video.{' '}
          <Link href="/soon">See the roadmap</Link>.
        </p>
      </div>
    </>
  )
}

export function Security() {
  useTitle('Security')
  return (
    <>
      <PageHead label="Company · Security" title="How we think about security.">
        <p>The short version: assume our servers can be compromised, and make sure that still doesn’t expose what you say.</p>
      </PageHead>
      <div className="prose-mycel mx-auto max-w-[720px] px-6">
        <h2>Design principles</h2>
        <ul>
          <li>Encryption and verification happen on your device, never on our servers.</li>
          <li>
            Our relay holds no key that can open a conversation. It writes no log per request, and
            our web servers keep no access logs.
          </li>
          <li>Accounts are stored as a fingerprint of their secret. There are no emails, names or passwords to leak.</li>
          <li>
            Treasury keys are split: the server only holds a small hot wallet; the reserve sits in
            cold storage with no key on any server.
          </li>
          <li>
            Payment addresses are created per deposit by a contract that can only send funds to
            Mycel’s collector. Deposits are capped at $1,000 until that contract has been externally
            audited.
          </li>
        </ul>
        <h2>Reviews</h2>
        <p>
          Every change to the relay and the client goes through automated tests and an internal
          security review before release. An external audit of the deposit contract is planned
          before the per-deposit cap is raised; results will be published here.
        </p>
        <h2>Known limits</h2>
        <p>
          The little Mycel can still see — that an account is active, when, and amounts — is listed
          openly in <Link href="/learn/how-anonymous-is-mycel">How anonymous is Mycel?</Link>.
        </p>
        <h2>Reporting a vulnerability</h2>
        <p>
          A dedicated, encrypted reporting channel will be published here shortly. Until then,
          please don’t publish details of a vulnerability before we have had a chance to fix it.
        </p>
      </div>
    </>
  )
}

type Check = { name: string; state: 'checking' | 'ok' | 'down' | 'warn'; detail: string }

async function run(): Promise<Check[]> {
  const get = async (path: string) => {
    const r = await fetch(`${API_URL}${path}`, { cache: 'no-store' })
    if (!r.ok) throw new Error(String(r.status))
    return r
  }
  const out: Check[] = []
  const t0 = performance.now()
  try {
    await get('/health')
    out.push({ name: 'API', state: 'ok', detail: `responding in ${Math.round(performance.now() - t0)} ms` })
  } catch {
    out.push({ name: 'API', state: 'down', detail: 'not responding' })
  }
  try {
    const d = await (await get('/mycel/models')).json()
    const n = d.models.length
    out.push({ name: 'Models in enclaves', state: n > 0 ? 'ok' : 'warn', detail: `${n} available` })
  } catch {
    out.push({ name: 'Models in enclaves', state: 'down', detail: 'catalogue unavailable' })
  }
  try {
    const d = await (await get('/mycel/deposit/info')).json()
    out.push({
      name: 'Top-ups',
      state: 'ok',
      detail: d.methods.map((m: { symbol: string }) => m.symbol).join(', '),
    })
  } catch {
    out.push({ name: 'Top-ups', state: 'down', detail: 'unavailable' })
  }
  try {
    const d = await (await get('/mycel/credits/keys')).json()
    const same = d.fingerprint === CREDIT_KEYS_FINGERPRINT
    out.push({
      name: 'Anonymous credits',
      state: same ? 'ok' : 'warn',
      detail: same ? 'signing keys match the published fingerprint' : 'keys differ from the published fingerprint',
    })
  } catch {
    out.push({ name: 'Anonymous credits', state: 'down', detail: 'unavailable' })
  }
  return out
}

export function Status() {
  useTitle('Status')
  const [checks, setChecks] = useState<Check[] | null>(null)
  const [at, setAt] = useState('')
  useEffect(() => {
    const go = () =>
      run().then((c) => {
        setChecks(c)
        setAt(new Date().toLocaleTimeString())
      })
    go()
    const t = setInterval(go, 30_000)
    return () => clearInterval(t)
  }, [])
  const allOk = checks?.every((c) => c.state === 'ok')
  return (
    <>
      <PageHead label="Company · Status" title={checks ? (allOk ? 'All systems normal.' : 'Something needs attention.') : 'Checking…'}>
        <p>Checked live from your browser, every 30 seconds. Nothing here comes from a status provider.</p>
      </PageHead>
      <div className="mx-auto max-w-6xl px-6">
        <div className="overflow-hidden rounded-xl border border-rule">
          {(checks ?? [{ name: '…', state: 'checking', detail: '' } as Check]).map((c) => (
            <div key={c.name} className="flex items-center gap-4 border-b border-rule/70 px-5 py-4 last:border-0">
              <span
                className={`size-2 rounded-full ${
                  c.state === 'ok'
                    ? 'bg-mint shadow-[0_0_8px_var(--color-mint)]'
                    : c.state === 'warn'
                      ? 'bg-amber-300'
                      : c.state === 'down'
                        ? 'bg-red-400'
                        : 'animate-pulse bg-faint'
                }`}
              />
              <span className="w-48 text-[15px] text-ink">{c.name}</span>
              <span className="text-[14px] text-mute">{c.detail}</span>
            </div>
          ))}
        </div>
        {at && <p className="mt-4 font-mono text-[12px] text-faint">Last check {at}</p>}
      </div>
    </>
  )
}
