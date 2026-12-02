import Nav from './components/Nav'
import { Footer } from './components/parts'
import Api from './pages/Api'
import { About, Security, Status } from './pages/Company'
import Home from './pages/Home'
import Nodes from './pages/Nodes'
import { ModelPage, Models } from './pages/ModelsPages'
import { ArticlePage, Learn, NotFound, Soon } from './pages/Other'
import Pricing from './pages/Pricing'
import { usePath } from './router'

function Page({ path }: { path: string }) {
  let decoded = path
  try {
    decoded = decodeURIComponent(path)
  } catch {
    // Adresse mal encodée (« %E0%A4%A ») : on garde le texte brut, qui mène à la page 404.
  }
  const p = decoded.replace(/\/+$/, '') || '/'
  if (p === '/') return <Home />
  if (p === '/api') return <Api />
  if (p === '/models') return <Models />
  if (p.startsWith('/models/')) return <ModelPage id={p.slice('/models/'.length)} />
  if (p === '/pricing') return <Pricing />
  if (p === '/soon') return <Soon />
  if (p === '/learn') return <Learn />
  if (p.startsWith('/learn/')) return <ArticlePage slug={p.slice('/learn/'.length)} />
  if (p === '/nodes') return <Nodes />
  if (p === '/about') return <About />
  if (p === '/security') return <Security />
  if (p === '/status') return <Status />
  return <NotFound />
}

export default function App() {
  const path = usePath()
  return (
    <>
      <Nav />
      <main>
        <Page path={path} />
      </main>
      <Footer />
    </>
  )
}
