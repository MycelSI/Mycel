import Nav from './components/Nav'
import { Footer } from './components/parts'
import Api from './pages/Api'
import Home from './pages/Home'
import { ArticlePage, Learn, Models, NotFound, Soon } from './pages/Other'
import { usePath } from './router'

function Page({ path }: { path: string }) {
  const p = path.replace(/\/+$/, '') || '/'
  if (p === '/') return <Home />
  if (p === '/api') return <Api />
  if (p === '/models') return <Models />
  if (p === '/soon') return <Soon />
  if (p === '/learn') return <Learn />
  if (p.startsWith('/learn/')) return <ArticlePage slug={p.slice('/learn/'.length)} />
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
