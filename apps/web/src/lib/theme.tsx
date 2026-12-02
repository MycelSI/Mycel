// Thème clair ou sombre : choix gardé dans ce navigateur (rien de personnel), appliqué avant
// le premier rendu pour éviter un éclair de la mauvaise couleur.
import { useState } from 'react'

export type Theme = 'dark' | 'light'
const KEY = 'mycel.theme'

export function savedTheme(): Theme {
  return localStorage.getItem(KEY) === 'light' ? 'light' : 'dark'
}

export function applyTheme(t: Theme) {
  document.documentElement.dataset.theme = t
  localStorage.setItem(KEY, t)
}

const sun = 'M12 4V2M12 22v-2M4 12H2M22 12h-2M5.6 5.6 4.2 4.2M19.8 19.8l-1.4-1.4M5.6 18.4l-1.4 1.4M19.8 4.2l-1.4 1.4M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8z'
const moon = 'M20 14.5A8 8 0 0 1 9.5 4 8 8 0 1 0 20 14.5z'

/** Interrupteur clair / sombre. `compact` : icône seule (barre latérale étroite). */
export function ThemeToggle({ compact = false }: { compact?: boolean }) {
  const [theme, setTheme] = useState<Theme>(savedTheme)
  const next: Theme = theme === 'dark' ? 'light' : 'dark'
  return (
    <button
      type="button"
      role="switch"
      aria-checked={theme === 'light'}
      title={`Switch to ${next} mode`}
      onClick={() => {
        applyTheme(next)
        setTheme(next)
      }}
      className="flex items-center gap-2.5 rounded-lg px-3 py-2 text-[13px] text-mute transition hover:bg-deep hover:text-ink"
    >
      <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
        <path d={theme === 'dark' ? moon : sun} />
      </svg>
      {!compact && <span className="hidden lg:inline">{theme === 'dark' ? 'Dark mode' : 'Light mode'}</span>}
      <span className={`relative ml-auto ${compact ? 'hidden' : 'hidden lg:inline-block'} h-4 w-7 rounded-full border transition ${theme === 'light' ? 'border-mint/50 bg-mint/20' : 'border-rule bg-night'}`}>
        <span className={`absolute top-0.5 size-2.5 rounded-full transition-all ${theme === 'light' ? 'left-[13px] bg-mint' : 'left-0.5 bg-faint'}`} />
      </span>
    </button>
  )
}
