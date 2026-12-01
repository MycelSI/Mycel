import { useEffect, useState } from 'react'
import { core, errorText, SITE_URL } from '../lib/core'
import { saveSession, type Session } from '../lib/session'
import { discoverWallets, signWith, type WalletInfo } from '../lib/wallet'
import { ThemeToggle } from '../lib/theme'

async function sigFingerprint(sig: string) {
  const h = await crypto.subtle.digest('SHA-256', new TextEncoder().encode('mycel-sig-check/' + sig.toLowerCase().slice(0, 130)))
  return Array.from(new Uint8Array(h).slice(0, 12), (b) => b.toString(16).padStart(2, '0')).join('')
}

type Step = 'choose' | 'second' | 'phrase-new' | 'phrase-restore'

export default function Connect({ onSession }: { onSession: (s: Session) => void }) {
  const [wallets, setWallets] = useState<WalletInfo[]>([])
  const [step, setStep] = useState<Step>('choose')
  const [busy, setBusy] = useState('')
  const [error, setError] = useState('')
  const [pending, setPending] = useState<{ w: WalletInfo; sig: string; address: string } | null>(null)
  const [phrase, setPhrase] = useState('')
  const [saved, setSaved] = useState(false)

  useEffect(() => discoverWallets((w) => setWallets((l) => [...l, w])), [])

  const finish = (s: Session) => {
    saveSession(s)
    onSession(s)
  }

  const connect = async (w: WalletInfo) => {
    setError('')
    setBusy(w.name)
    try {
      const m = await core()
      const { signature, address } = await signWith(w.provider, m.walletMessage())
      const known = localStorage.getItem('mycel.wallet.' + address.toLowerCase())
      const fp = await sigFingerprint(signature)
      if (known === fp) {
        finish({ kind: 'wallet', secret: signature, chatIndex: 0, walletName: w.name, address })
        return
      }
      // Premier passage sur cet appareil : on vérifie que ce wallet signe toujours pareil,
      // sinon il ne retrouverait jamais son compte.
      setPending({ w, sig: signature, address })
      setStep('second')
    } catch (e) {
      setError(errorText(e))
    } finally {
      setBusy('')
    }
  }

  const confirmSecond = async () => {
    if (!pending) return
    setError('')
    setBusy('second')
    try {
      const m = await core()
      const { signature } = await signWith(pending.w.provider, m.walletMessage())
      if (!m.sameWalletKey(pending.sig, signature)) {
        setError(
          'This wallet gives a different signature every time, so it could never reopen the same account. Use another wallet, or a recovery phrase.',
        )
        setStep('choose')
        return
      }
      localStorage.setItem('mycel.wallet.' + pending.address.toLowerCase(), await sigFingerprint(signature))
      finish({ kind: 'wallet', secret: signature, chatIndex: 0, walletName: pending.w.name, address: pending.address })
    } catch (e) {
      setError(errorText(e))
    } finally {
      setBusy('')
    }
  }

  const startPhrase = async () => {
    const m = await core()
    setPhrase(m.newPhrase())
    setSaved(false)
    setStep('phrase-new')
  }

  const restore = async () => {
    setError('')
    try {
      const m = await core()
      finish({ kind: 'phrase', secret: m.normalizePhrase(phrase), chatIndex: 0 })
    } catch (e) {
      setError(errorText(e))
    }
  }

  return (
    <div className="grid min-h-full place-items-center px-6 py-16">
      <div className="fixed bottom-4 left-4">
        <ThemeToggle />
      </div>
      <div className="w-full max-w-[440px]">
        <img src="/logo.png" alt="" className="size-10" />
        <h1 className="mt-6 text-3xl font-medium tracking-tight">The AI no one can read</h1>

        {step === 'choose' && (
          <>
            <p className="mt-3 text-[15px] leading-relaxed text-mute">
              Connect a wallet to open your account. You sign a message — no transaction, no fee —
              and your wallet address is never sent to Mycel.
            </p>
            <div className="mt-8 space-y-2">
              {wallets.map((w) => (
                <button
                  key={w.uuid}
                  type="button"
                  disabled={!!busy}
                  onClick={() => connect(w)}
                  className="flex w-full items-center gap-3 rounded-xl border border-rule bg-deep/40 px-4 py-3.5 text-left transition hover:border-slate disabled:opacity-60"
                >
                  {w.icon ? <img src={w.icon} alt="" className="size-7 rounded-md" /> : <span className="size-7 rounded-md bg-slate-dim" />}
                  <span className="flex-1 text-[15px] text-ink">{w.name}</span>
                  <span className="text-[13px] text-faint">{busy === w.name ? 'Waiting for signature…' : 'Connect'}</span>
                </button>
              ))}
              {wallets.length === 0 && (
                <p className="rounded-xl border border-rule px-4 py-4 text-[14px] text-mute">
                  No wallet found in this browser. Install Rabby, Phantom or MetaMask — or use a recovery phrase below.
                </p>
              )}
            </div>
            <div className="mt-8 border-t border-rule pt-6 text-[14px] text-mute">
              No wallet?{' '}
              <button type="button" onClick={startPhrase} className="text-ink underline decoration-faint underline-offset-4 hover:decoration-mint">
                Create an account with a recovery phrase
              </button>{' '}
              or{' '}
              <button type="button" onClick={() => setStep('phrase-restore')} className="text-ink underline decoration-faint underline-offset-4 hover:decoration-mint">
                restore one
              </button>
              .
            </div>
          </>
        )}

        {step === 'second' && (
          <>
            <p className="mt-3 text-[15px] leading-relaxed text-mute">
              First time on this device: sign once more. Mycel checks that your wallet always gives
              the same signature, because that signature <em>is</em> your account key.
            </p>
            <div className="mt-8 flex gap-3">
              <button type="button" className="btn" disabled={!!busy} onClick={confirmSecond}>
                {busy ? 'Waiting for signature…' : 'Sign again'}
              </button>
              <button type="button" className="btn-ghost" onClick={() => setStep('choose')}>
                Back
              </button>
            </div>
          </>
        )}

        {step === 'phrase-new' && (
          <>
            <p className="mt-3 text-[15px] leading-relaxed text-mute">
              These 12 words are your account. Write them down and keep them offline. Anyone who has
              them has your account; without them, nobody — not even Mycel — can recover it.
            </p>
            <ol className="mt-6 grid grid-cols-3 gap-2 rounded-xl border border-rule bg-deep/40 p-4 font-mono text-[14px]">
              {phrase.split(' ').map((w, i) => (
                <li key={i} className="text-ink">
                  <span className="mr-1.5 text-faint">{i + 1}</span>
                  {w}
                </li>
              ))}
            </ol>
            <label className="mt-5 flex items-center gap-2.5 text-[14px] text-mute">
              <input type="checkbox" checked={saved} onChange={(e) => setSaved(e.target.checked)} className="accent-[var(--color-mint)]" />
              I have written these words down.
            </label>
            <div className="mt-6 flex gap-3">
              <button type="button" className="btn" disabled={!saved} onClick={() => finish({ kind: 'phrase', secret: phrase, chatIndex: 0 })}>
                Open my account
              </button>
              <button type="button" className="btn-ghost" onClick={() => setStep('choose')}>
                Back
              </button>
            </div>
          </>
        )}

        {step === 'phrase-restore' && (
          <>
            <p className="mt-3 text-[15px] text-mute">Enter your 12 words, separated by spaces.</p>
            <textarea value={phrase} onChange={(e) => setPhrase(e.target.value)} rows={3} className="field mt-5 font-mono" spellCheck={false} autoComplete="off" />
            <div className="mt-5 flex gap-3">
              <button type="button" className="btn" onClick={restore}>
                Restore
              </button>
              <button type="button" className="btn-ghost" onClick={() => setStep('choose')}>
                Back
              </button>
            </div>
          </>
        )}

        {error && <p className="mt-5 rounded-lg border border-red-400/30 bg-red-400/5 px-4 py-3 text-[14px] text-red-300">{error}</p>}

        <p className="mt-10 text-[13px] leading-relaxed text-faint">
          New accounts get a few free answers every two days. Messages are encrypted on this device
          for a verified GPU enclave. <a href={`${SITE_URL}/learn/how-a-message-travels`} className="underline decoration-faint underline-offset-4 hover:text-mute">How it works</a>
        </p>
      </div>
    </div>
  )
}
