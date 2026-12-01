// Rendu sûr des réponses : titres, gras, italique, code, liens, listes (imbriquées), citations,
// tableaux, séparateurs, et les formules LaTeX courantes converties en symboles. Aucun HTML
// n'est interprété (pas de `dangerouslySetInnerHTML`) : une réponse ne peut pas injecter de
// contenu actif dans la page.
import { useState, type ReactNode } from 'react'
import { mathToText } from '../lib/latex'

// ---------------------------------------------------------------------------
// En ligne : code, gras, italique, barré, liens
// ---------------------------------------------------------------------------

function safeHref(url: string): string | null {
  try {
    const u = new URL(url)
    return u.protocol === 'https:' || u.protocol === 'http:' ? u.href : null
  } catch {
    return null
  }
}

function inline(text: string, key = 'i'): ReactNode[] {
  const out: ReactNode[] = []
  const re = /(`[^`\n]+`)|(\*\*[^\n]+?\*\*|__[^\n]+?__)|(~~[^\n]+?~~)|(\[[^\]\n]+\]\([^)\s]+\))|((?<![\w*])\*(?!\s)[^*\n]+?\*(?!\w)|(?<!\w)_(?!\s)[^_\n]+?_(?!\w))/g
  let last = 0
  let m: RegExpExecArray | null
  while ((m = re.exec(text))) {
    if (m.index > last) out.push(text.slice(last, m.index))
    const t = m[0]
    const k = `${key}-${m.index}`
    if (m[1]) {
      out.push(
        <code key={k} className="rounded bg-deep px-1.5 py-0.5 font-mono text-[0.88em] text-glow">
          {t.slice(1, -1)}
        </code>,
      )
    } else if (m[2]) {
      out.push(
        <strong key={k} className="font-semibold text-ink">
          {inline(t.slice(2, -2), k)}
        </strong>,
      )
    } else if (m[3]) {
      out.push(
        <del key={k} className="text-faint">
          {inline(t.slice(2, -2), k)}
        </del>,
      )
    } else if (m[4]) {
      const [, label, url] = t.match(/^\[([^\]]+)\]\(([^)]+)\)$/) ?? []
      const href = safeHref(url ?? '')
      out.push(
        href ? (
          <a key={k} href={href} target="_blank" rel="noopener noreferrer nofollow" className="text-ink underline decoration-faint underline-offset-4 hover:decoration-mint">
            {inline(label, k)}
          </a>
        ) : (
          label
        ),
      )
    } else {
      out.push(
        <em key={k} className="italic">
          {inline(t.slice(1, -1), k)}
        </em>,
      )
    }
    last = m.index + t.length
  }
  if (last < text.length) out.push(text.slice(last))
  return out
}

// ---------------------------------------------------------------------------
// Blocs
// ---------------------------------------------------------------------------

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

type ListItem = { indent: number; ordered: boolean; text: string; start: number }

const LIST_RE = /^(\s*)([-*+•]|\d+[.)])\s+(.*)$/

/** Liste (imbriquée d'après l'indentation). */
function List({ items, k }: { items: ListItem[]; k: string }) {
  const base = items[0].indent
  const groups: { item: ListItem; children: ListItem[] }[] = []
  for (const it of items) {
    if (it.indent > base && groups.length) groups[groups.length - 1].children.push(it)
    else groups.push({ item: it, children: [] })
  }
  const ordered = items[0].ordered
  const Tag = ordered ? 'ol' : 'ul'
  return (
    <Tag start={ordered ? items[0].start : undefined} className={`my-2 space-y-1.5 pl-6 ${ordered ? 'list-decimal' : 'list-disc'} marker:text-faint`}>
      {groups.map((g, i) => (
        <li key={i} className="pl-1">
          {inline(g.item.text, `${k}-${i}`)}
          {g.children.length > 0 && <List items={g.children} k={`${k}-${i}`} />}
        </li>
      ))}
    </Tag>
  )
}

function splitRow(line: string): string[] {
  return line
    .trim()
    .replace(/^\||\|$/g, '')
    .split('|')
    .map((c) => c.trim())
}

function Table({ rows, k }: { rows: string[]; k: string }) {
  const head = splitRow(rows[0])
  const body = rows.slice(2).map(splitRow)
  return (
    <div className="scroll-thin my-3 overflow-x-auto rounded-lg border border-rule">
      <table className="w-full border-collapse text-[14px]">
        <thead className="bg-deep">
          <tr>
            {head.map((h, i) => (
              <th key={i} className="border-b border-rule px-3 py-2 text-left font-medium text-ink">
                {inline(h, `${k}-h${i}`)}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {body.map((r, i) => (
            <tr key={i} className="border-b border-rule/60 last:border-0">
              {head.map((_, j) => (
                <td key={j} className="px-3 py-2 align-top">
                  {inline(r[j] ?? '', `${k}-${i}-${j}`)}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  )
}

const headingClass = ['', 'mt-6 mb-2 text-[20px] font-semibold', 'mt-6 mb-2 text-[18px] font-semibold', 'mt-5 mb-1.5 text-[16px] font-semibold', 'mt-4 mb-1 text-[15px] font-semibold']

/** Découpe un texte (hors blocs de code) en blocs rendus. */
function blocks(text: string, key: string): ReactNode[] {
  const lines = mathToText(text).split('\n')
  const out: ReactNode[] = []
  let para: string[] = []
  const flush = () => {
    if (para.length) {
      out.push(
        <p key={`${key}-p${out.length}`} className="my-2 whitespace-pre-wrap">
          {inline(para.join('\n'), `${key}-p${out.length}`)}
        </p>,
      )
      para = []
    }
  }
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i]
    const k = `${key}-${i}`
    if (!line.trim()) {
      flush()
      continue
    }
    const h = line.match(/^\s{0,3}(#{1,6})\s+(.*?)\s*#*\s*$/)
    if (h) {
      flush()
      const level = Math.min(h[1].length, 4)
      out.push(
        <p key={k} className={`${headingClass[level]} text-ink`}>
          {inline(h[2], k)}
        </p>,
      )
      continue
    }
    if (/^\s{0,3}([-*_])(\s*\1){2,}\s*$/.test(line)) {
      flush()
      out.push(<hr key={k} className="my-5 border-rule" />)
      continue
    }
    if (/^\s*>/.test(line)) {
      flush()
      const quote: string[] = []
      while (i < lines.length && /^\s*>/.test(lines[i])) quote.push(lines[i++].replace(/^\s*>\s?/, ''))
      i--
      out.push(
        <blockquote key={k} className="my-3 border-l-2 border-slate pl-4 text-mute">
          {blocks(quote.join('\n'), k)}
        </blockquote>,
      )
      continue
    }
    if (/^\s*\|.*\|\s*$/.test(line) && i + 1 < lines.length && /^\s*\|?\s*:?-{2,}/.test(lines[i + 1])) {
      flush()
      const rows: string[] = []
      while (i < lines.length && /^\s*\|.*\|?\s*$/.test(lines[i]) && lines[i].trim()) rows.push(lines[i++])
      i--
      out.push(<Table key={k} rows={rows} k={k} />)
      continue
    }
    if (LIST_RE.test(line)) {
      flush()
      const items: ListItem[] = []
      while (i < lines.length) {
        const l = lines[i]
        const m = l.match(LIST_RE)
        if (m) {
          const marker = m[2]
          items.push({ indent: m[1].replace(/\t/g, '    ').length, ordered: /\d/.test(marker), text: m[3], start: parseInt(marker, 10) || 1 })
          i++
        } else if (l.trim() && /^\s{2,}/.test(l) && items.length) {
          // Suite d'un élément sur la ligne suivante.
          items[items.length - 1].text += ' ' + l.trim()
          i++
        } else if (!l.trim() && i + 1 < lines.length && LIST_RE.test(lines[i + 1])) {
          i++
        } else break
      }
      i--
      out.push(<List key={k} items={items} k={k} />)
      continue
    }
    para.push(line)
  }
  flush()
  return out
}

export default function Markdown({ text }: { text: string }) {
  // Blocs de code d'abord : leur contenu n'est jamais interprété.
  const parts = text.split(/^\s*```/m)
  return (
    <div className="text-[15px] leading-[1.7] text-ink/90">
      {parts.map((part, i) => {
        if (i % 2 === 1) {
          const nl = part.indexOf('\n')
          const lang = nl > -1 ? part.slice(0, nl).trim() : ''
          return <Code key={i} lang={lang} code={nl > -1 ? part.slice(nl + 1).replace(/\n\s*$/, '') : ''} />
        }
        return blocks(part, String(i))
      })}
    </div>
  )
}
