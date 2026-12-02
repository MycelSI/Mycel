import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import './index.css'
import App from './App.tsx'
import { installNetwork } from './lib/nym'
import { applyTheme, savedTheme } from './lib/theme'

// Avant toute requête : en mode Nym, tout ce qui sort passe par le mixnet.
installNetwork()
applyTheme(savedTheme())

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <App />
  </StrictMode>,
)
