// Rendu minimal et sûr des réponses : blocs de code, code en ligne, gras, listes. Aucun HTML
// n'est interprété (pas de `dangerouslySetInnerHTML`) : une réponse ne peut pas injecter de
// contenu actif dans la page.
import { Fragment, useState, type ReactNode } from 'react'

function inline(text: string): ReactNode[] {
  const out: ReactNode[] = []
  const re = /(`[^`\n]+`|\*\*[^*\n]+\*\*)/g
  let last = 0
  let m: RegExpExecArray | null
  while ((m = re.exec(text))) {
    if (m.index > last) out.push(text.slice(last, m.index))
    const t = m[0]
    out.push(
      t.startsWith('`') ? (
        <code key={m.index} className="rounded bg-deep px-1.5 py-0.5 font-mono text-[0.88em] text-glow">
          {t.slice(1, -1)}
        </code>
      ) : (
        <strong key={m.index} className="font-medium text-ink">
          {t.slice(2, -2)}
        </strong>
      ),
    )
    last = m.index + t.length
  }
  if (last < text.length) out.push(text.slice(last))
  return out
}

function Code({ lang, code }: { lang: string; code: string }) {
  const [copied, setCopied] = useState(false)
  return (
    <div className="my-3 overflow-hidden rounded-lg border border-rule bg-night">
      <div className="flex items-center justify-between border-b border-rule px-3 py-1.5">
        <span className="font-mono text-[11px] text-faint">{lang || 'code'}</span>
        <button
          type="button"
          className="text-[12px] text-faint hover:text-ink"
          onClick={() => {
            navigator.clipboard.writeText(code)
            setCopied(true)
            setTimeout(() => setCopied(false), 1500)
          }}
        >
          {copied ? 'Copied' : 'Copy'}
        </button>
      </div>
      <pre className="scroll-thin overflow-x-auto px-4 py-3 font-mono text-[13px] leading-relaxed text-ink">
        <code>{code}</code>
      </pre>
    </div>
  )
}

export default function Markdown({ text }: { text: string }) {
  const parts = text.split(/```/)
  return (
    <div className="text-[15px] leading-[1.7] text-ink/90">
      {parts.map((part, i) => {
        if (i % 2 === 1) {
          const nl = part.indexOf('\n')
          const lang = nl > -1 ? part.slice(0, nl).trim() : ''
          return <Code key={i} lang={lang} code={nl > -1 ? part.slice(nl + 1).replace(/\n$/, '') : part} />
        }
        return (
          <Fragment key={i}>
            {part
              .split(/\n{2,}/)
              .filter((b) => b.trim())
              .map((block, j) => {
                const lines = block.split('\n')
                if (lines.every((l) => /^\s*([-*]|\d+\.)\s/.test(l))) {
                  return (
                    <ul key={j} className="my-2 list-disc space-y-1 pl-5">
                      {lines.map((l, k) => (
                        <li key={k}>{inline(l.replace(/^\s*([-*]|\d+\.)\s/, ''))}</li>
                      ))}
                    </ul>
                  )
                }
                const h = block.match(/^(#{1,3})\s+(.*)$/)
                if (h && lines.length === 1) {
                  return (
                    <p key={j} className="mb-1 mt-4 text-[16px] font-medium text-ink">
                      {inline(h[2])}
                    </p>
                  )
                }
                return (
                  <p key={j} className="my-2 whitespace-pre-wrap">
                    {inline(block)}
                  </p>
                )
              })}
          </Fragment>
        )
      })}
    </div>
  )
}
