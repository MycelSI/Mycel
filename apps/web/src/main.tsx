import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import './index.css'
import App from './App.tsx'
import { installNetwork } from './lib/network'
import { applyTheme, savedTheme } from './lib/theme'

// Avant toute requête : par défaut, tout ce qui sort passe par Tor (voir lib/network.ts).
installNetwork()
applyTheme(savedTheme())

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <App />
  </StrictMode>,
)
