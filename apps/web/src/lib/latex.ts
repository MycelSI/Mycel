// Formules LaTeX courantes → texte lisible (les modèles écrivent parfois $\rightarrow$ ou $x^2$).


const symbols: Record<string, string> = {
  rightarrow: '→', to: '→', leftarrow: '←', gets: '←', leftrightarrow: '↔', Rightarrow: '⇒', implies: '⇒',
  Leftarrow: '⇐', Leftrightarrow: '⇔', iff: '⇔', uparrow: '↑', downarrow: '↓', mapsto: '↦', longrightarrow: '⟶',
  times: '×', cdot: '·', div: '÷', pm: '±', mp: '∓', leq: '≤', le: '≤', geq: '≥', ge: '≥', neq: '≠', ne: '≠',
  approx: '≈', sim: '∼', equiv: '≡', propto: '∝', infty: '∞', sum: '∑', prod: '∏', int: '∫', partial: '∂',
  nabla: '∇', in: '∈', notin: '∉', subset: '⊂', subseteq: '⊆', cup: '∪', cap: '∩', emptyset: '∅', forall: '∀',
  exists: '∃', neg: '¬', land: '∧', lor: '∨', degree: '°', circ: '°', prime: '′', ldots: '…', dots: '…',
  cdots: '⋯', checkmark: '✓', star: '★', bullet: '•', alpha: 'α', beta: 'β', gamma: 'γ', delta: 'δ',
  epsilon: 'ε', varepsilon: 'ε', theta: 'θ', lambda: 'λ', mu: 'μ', pi: 'π', rho: 'ρ', sigma: 'σ', tau: 'τ',
  phi: 'φ', varphi: 'φ', omega: 'ω', Delta: 'Δ', Gamma: 'Γ', Lambda: 'Λ', Pi: 'Π', Sigma: 'Σ', Omega: 'Ω',
  Phi: 'Φ', Theta: 'Θ', quad: ' ', qquad: '  ', '%': '%', $: '$', '&': '&', '#': '#', _: '_', ',': ' ', ';': ' ',
}
const sup: Record<string, string> = { 0: '⁰', 1: '¹', 2: '²', 3: '³', 4: '⁴', 5: '⁵', 6: '⁶', 7: '⁷', 8: '⁸', 9: '⁹', '+': '⁺', '-': '⁻', n: 'ⁿ', i: 'ⁱ', '(': '⁽', ')': '⁾', '=': '⁼' }
const sub: Record<string, string> = { 0: '₀', 1: '₁', 2: '₂', 3: '₃', 4: '₄', 5: '₅', 6: '₆', 7: '₇', 8: '₈', 9: '₉', '+': '₊', '-': '₋', '(': '₍', ')': '₎', '=': '₌' }

const script = (s: string, table: Record<string, string>, mark: string) =>
  [...s].every((c) => table[c]) ? [...s].map((c) => table[c]).join('') : `${mark}(${s})`

/** Convertit une formule LaTeX simple en texte lisible. */
export function latexToText(src: string): string {
  let s = src
  for (let i = 0; i < 4; i++) {
    s = s
      .replace(/\\frac\s*\{([^{}]*)\}\s*\{([^{}]*)\}/g, '($1)/($2)')
      .replace(/\\sqrt\s*\{([^{}]*)\}/g, '√($1)')
      .replace(/\\(?:text|mathrm|mathbf|mathit|textbf|operatorname|boxed)\s*\{([^{}]*)\}/g, '$1')
      .replace(/\^\s*\{\\circ\}|\^\\circ/g, '°')
      .replace(/\^\s*\{([^{}]*)\}/g, (_, x: string) => script(x, sup, '^'))
      .replace(/_\s*\{([^{}]*)\}/g, (_, x: string) => script(x, sub, '_'))
  }
  s = s
    .replace(/\^([0-9a-z+-])/gi, (_, x: string) => script(x, sup, '^'))
    .replace(/_([0-9])/g, (_, x: string) => script(x, sub, '_'))
    .replace(/\\(?:left|right|displaystyle|limits)(?![A-Za-z])/g, '')
    .replace(/\\([A-Za-z]+|[%$&#_,;])/g, (m, name: string) => (Object.hasOwn(symbols, name) ? symbols[name] : m))
    .replace(/\(([^()\s]{1,3})\)\/\(([^()\s]{1,3})\)/g, '$1/$2')
    .replace(/[{}]/g, '')
    .replace(/\s+/g, ' ')
  return s.trim()
}

/** Remplace les formules ($…$, \(…\), \[…\]) d'un texte par leur version lisible. */
export function mathToText(text: string): string {
  return text
    .replace(/\\\[([\s\S]+?)\\\]/g, (_, m: string) => latexToText(m))
    .replace(/\\\(([\s\S]+?)\\\)/g, (_, m: string) => latexToText(m))
    // « $$ » seul est souvent un prix (tableaux de budget) : formule seulement si elle en a l'air.
    .replace(/\$\$([^$|]+?)\$\$/g, (whole, m: string) => (/\\|\^|_|=/.test(m) ? latexToText(m) : whole))
    .replace(/\$([^$\n]+?)\$/g, (whole, m: string) => (/\\|\^|_|[=<>]/.test(m) ? latexToText(m) : whole))
}

