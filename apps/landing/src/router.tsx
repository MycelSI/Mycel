// Routeur minimal (History API) : le site n'a que quelques pages, pas besoin d'une bibliothèque.
import { useEffect, useState, type AnchorHTMLAttributes, type MouseEvent } from 'react'

const listeners = new Set<() => void>()

export function navigate(to: string) {
  if (to === location.pathname + location.hash) return
  history.pushState(null, '', to)
  listeners.forEach((l) => l())
  const hash = to.split('#')[1]
  if (hash) document.getElementById(hash)?.scrollIntoView({ behavior: 'smooth' })
  else window.scrollTo({ top: 0 })
}

export function usePath(): string {
  const [path, setPath] = useState(location.pathname)
  useEffect(() => {
    const update = () => setPath(location.pathname)
    listeners.add(update)
    addEventListener('popstate', update)
    return () => {
      listeners.delete(update)
      removeEventListener('popstate', update)
    }
  }, [])
  return path
}

/** Lien interne : navigation sans rechargement, lien normal sinon (clic milieu, Ctrl…). */
export function Link({ href, onClick, ...rest }: AnchorHTMLAttributes<HTMLAnchorElement> & { href: string }) {
  const internal = href.startsWith('/')
  const handle = (e: MouseEvent<HTMLAnchorElement>) => {
    onClick?.(e)
    if (!internal || e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey) return
    e.preventDefault()
    navigate(href)
  }
  return <a href={href} onClick={handle} {...rest} />
}

export function useTitle(title: string) {
  useEffect(() => {
    document.title = title ? `${title} — Mycel` : 'Mycel — The AI no one can read'
  }, [title])
}
