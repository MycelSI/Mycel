// Écran de connexion à Tor : rien ne part tant que le réseau privé n'est pas prêt. On peut
// continuer sans Tor pour cet onglet (plus rapide, moins privé : Mycel voit l'adresse IP).
import { useEffect, useState, type ReactNode } from 'react'
import { continueDirectThisTab, retryNetwork, useNet } from '../lib/network'

function Elapsed() {
  const [start] = useState(() => Date.now())
  const [now, setNow] = useState(start)
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), 1000)
    return () => clearInterval(t)
  }, [])
  return <span className="font-mono text-faint">{Math.round((now - start) / 1000)}s</span>
}

export default function NetworkGate({ children }: { children: ReactNode }) {
  const net = useNet()
  if (net.mode !== 'tor' || net.state === 'ready') return <>{children}</>
  const failed = net.state === 'failed'
  return (
    <div className="grid h-full place-items-center px-6">
      <div className="w-full max-w-md text-center">
        <img src="/logo.png" alt="" className="mx-auto size-10" />
        <h1 className="mt-6 text-2xl font-medium tracking-tight">
          {failed ? 'Tor is not reachable right now' : 'Connecting privately'}
        </h1>
        <p className="mx-auto mt-3 max-w-sm text-[14px] leading-relaxed text-mute">
          Mycel goes through the Tor network from this page: nobody, not even Mycel, can see your IP address. This takes a few seconds.
        </p>

        <div className="card mt-8 px-5 py-4 text-left text-[13px]">
          {failed ? (
            <span className="text-red-300">{net.error || 'The connection failed.'}</span>
          ) : (
            <span className="flex items-center gap-3 text-mute">
              <span className="size-2 shrink-0 animate-pulse rounded-full bg-mint" />
              <span className="flex-1">{net.step || 'Starting…'}</span>
              <Elapsed />
            </span>
          )}
        </div>

        <div className="mt-6 flex flex-col items-center gap-3">
          {failed && (
            <button type="button" className="btn w-full max-w-xs" onClick={retryNetwork}>
              Retry
            </button>
          )}
          <button
            type="button"
            className="btn-ghost w-full max-w-xs"
            onClick={continueDirectThisTab}
            title="For this tab only. Next time, Mycel connects through Tor again."
          >
            Continue without Tor
          </button>
          <p className="max-w-sm text-[12px] leading-relaxed text-faint">
            Faster, but less private: your messages stay end-to-end encrypted and your account stays separate from your payments, but Mycel sees your IP address while you are connected (it never keeps it). For this tab only.
          </p>
        </div>
      </div>
    </div>
  )
}
