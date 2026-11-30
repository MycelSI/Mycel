// L'interaction signature : on tape une phrase, elle est chiffrée pour de vrai dans le
// navigateur, et un point lumineux la porte le long du fil de mycélium jusqu'à l'enclave.
// Le relais, au milieu, n'affiche que ce qu'il voit : des octets.
import { useEffect, useRef, useState } from 'react'

// Les trois nœuds tombent au-dessus des trois colonnes (1/6, 1/2, 5/6 de la largeur).
const PATH = 'M 187 100 C 300 30, 430 160, 560 92 S 820 30, 933 84'

async function makeKey() {
  return crypto.subtle.generateKey({ name: 'AES-GCM', length: 256 }, false, ['encrypt'])
}

function hex(bytes: Uint8Array) {
  return Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('')
}

export default function Thread() {
  const [text, setText] = useState('Help me write a letter to my lawyer about the custody hearing.')
  const [cipher, setCipher] = useState('')
  const [arrived, setArrived] = useState(text)
  const key = useRef<CryptoKey | null>(null)
  const pulse = useRef<SVGAnimateMotionElement | null>(null)
  const timer = useRef<number | undefined>(undefined)

  useEffect(() => {
    let cancelled = false
    const run = async () => {
      key.current ??= await makeKey()
      const iv = crypto.getRandomValues(new Uint8Array(12))
      const ct = await crypto.subtle.encrypt({ name: 'AES-GCM', iv }, key.current, new TextEncoder().encode(text))
      if (cancelled) return
      setCipher(hex(iv) + hex(new Uint8Array(ct)))
      pulse.current?.beginElement()
      window.clearTimeout(timer.current)
      timer.current = window.setTimeout(() => setArrived(text), 1400)
    }
    const t = window.setTimeout(run, 180)
    return () => {
      cancelled = true
      window.clearTimeout(t)
    }
  }, [text])

  return (
    <section id="follow" className="relative border-y border-rule bg-deep/40">
      <div className="mx-auto max-w-6xl px-6 py-24">
        <p className="label">Follow one message</p>
        <h2 className="mt-4 max-w-2xl text-3xl font-medium tracking-tight sm:text-4xl">
          Type something you wouldn’t tell a stranger.
        </h2>
        <p className="mt-4 max-w-2xl text-mute">
          It is encrypted in this page as you type. Watch what each stop along the way gets to see.
        </p>

        {/* Le fil, sur grand écran. */}
        <div className="relative mt-10 hidden md:block" aria-hidden="true">
          <svg viewBox="0 30 1120 110" className="w-full overflow-visible">
            <path d={PATH} fill="none" stroke="var(--color-rule)" strokeWidth="1" />
            <path d={PATH} fill="none" className="thread" strokeWidth="1.4" strokeDasharray="2 10" />
            {[
              [187, 100],
              [560, 92],
              [933, 84],
            ].map(([x, y], i) => (
              <g key={i}>
                <circle cx={x} cy={y} r="18" fill="var(--color-mint)" opacity="0.08" />
                <circle cx={x} cy={y} r="6" fill="var(--color-night)" stroke="var(--color-glow)" strokeWidth="1.5" />
              </g>
            ))}
            <circle r="4" fill="var(--color-glow)" style={{ filter: 'drop-shadow(0 0 8px var(--color-mint))' }}>
              <animateMotion ref={pulse} dur="1.4s" begin="indefinite" fill="freeze" path={PATH} keyPoints="0;1" keyTimes="0;1" calcMode="spline" keySplines="0.4 0 0.2 1" />
            </circle>
          </svg>
        </div>

        <div className="mt-10 grid gap-10 md:mt-4 md:grid-cols-3 md:gap-8">
          <div>
            <p className="label">1 · Your device</p>
            <label htmlFor="msg" className="sr-only">
              Your message
            </label>
            <textarea
              id="msg"
              value={text}
              onChange={(e) => setText(e.target.value.slice(0, 280))}
              rows={5}
              className="mt-3 w-full resize-none rounded-lg border border-rule bg-night px-4 py-3 text-[15px] leading-relaxed text-ink outline-none transition focus:border-slate"
            />
            <p className="mt-2 text-sm text-faint">Plain text. It never leaves this box unencrypted.</p>
          </div>

          <div>
            <p className="label">2 · Mycel relay</p>
            <div className="mt-3 h-[142px] overflow-hidden rounded-lg border border-rule bg-night px-4 py-3">
              <p className="break-all font-mono text-[12px] leading-relaxed text-faint">{cipher || '…'}</p>
            </div>
            <p className="mt-2 text-sm text-faint">
              {cipher ? `${cipher.length / 2} bytes. ` : ''}This is all it can forward. No key, no log.
            </p>
          </div>

          <div>
            <p className="label">3 · GPU enclave</p>
            <div className="mt-3 h-[142px] overflow-hidden rounded-lg border border-slate/60 bg-gradient-to-b from-slate-dim/60 to-night px-4 py-3">
              <p className="text-[15px] leading-relaxed text-ink">{arrived}</p>
            </div>
            <p className="mt-2 flex items-center gap-2 text-sm text-mute">
              <span className="inline-block size-1.5 rounded-full bg-mint shadow-[0_0_8px_var(--color-mint)]" />
              Opened only after the machine proved what it is.
            </p>
          </div>
        </div>

        <p className="mt-12 max-w-3xl text-sm leading-relaxed text-faint">
          This demo really encrypts, with AES-256-GCM and a key that stays in your browser tab. Mycel
          itself goes further: a post-quantum key exchange (ML-KEM-768) to a key that exists only
          inside the attested enclave.
        </p>
      </div>
    </section>
  )
}
