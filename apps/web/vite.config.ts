import react from '@vitejs/plugin-react'
import tailwindcss from '@tailwindcss/vite'
import { defineConfig } from 'vite'

export default defineConfig({
  plugins: [react(), tailwindcss()],
  server: {
    host: '127.0.0.1',
    port: 5174,
    // Carte du réseau Tor (servie par la passerelle, comme Caddy le fait en production).
    proxy: { '/mycel/tor': process.env.MYCEL_TOR_DIR ?? 'https://api.mycels.xyz' },
  },
  preview: { host: '127.0.0.1', port: 4174, strictPort: true },
})
