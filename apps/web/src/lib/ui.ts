// Disposition de l'écran (panneaux repliés, largeurs) : gardée dans ce navigateur. Rien de
// personnel ici, donc pas chiffré avec le reste.
import { useSyncExternalStore } from 'react'

export type Ui = {
  /** Barre de navigation réduite aux icônes. */
  navCollapsed: boolean
  /** Liste des conversations masquée. */
  listHidden: boolean
  /** Largeur de la liste des conversations, en pixels. */
  listWidth: number
  /** Conversation sur toute la largeur au lieu d'une colonne de lecture. */
  wide: boolean
}

const KEY = 'mycel.ui'
const defaults: Ui = { navCollapsed: false, listHidden: false, listWidth: 260, wide: false }
export const LIST_MIN = 180
export const LIST_MAX = 520

function load(): Ui {
  try {
    return { ...defaults, ...JSON.parse(localStorage.getItem(KEY) ?? '{}') }
  } catch {
    return defaults
  }
}

let state = load()
const listeners = new Set<() => void>()

export function setUi(patch: Partial<Ui> | ((u: Ui) => Partial<Ui>)) {
  state = { ...state, ...(typeof patch === 'function' ? patch(state) : patch) }
  localStorage.setItem(KEY, JSON.stringify(state))
  listeners.forEach((l) => l())
}

export function useUi(): Ui {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l)
      return () => listeners.delete(l)
    },
    () => state,
  )
}
