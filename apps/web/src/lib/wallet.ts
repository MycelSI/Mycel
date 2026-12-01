// Wallets EVM présents dans le navigateur (Rabby, Phantom, MetaMask…), découverts par
// EIP-6963. Aucune bibliothèque, aucun service tiers : on parle directement au wallet.

export type Eip1193 = {
  request(args: { method: string; params?: unknown[] }): Promise<unknown>
}

export type WalletInfo = {
  uuid: string
  name: string
  icon: string
  rdns: string
  provider: Eip1193
}

/** Liste les wallets installés. `onFound` est appelé pour chacun, dès qu'il répond. */
export function discoverWallets(onFound: (w: WalletInfo) => void): () => void {
  const seen = new Set<string>()
  const handler = (e: Event) => {
    const d = (e as CustomEvent).detail as { info: Omit<WalletInfo, 'provider'>; provider: Eip1193 }
    if (!d?.info || seen.has(d.info.uuid)) return
    seen.add(d.info.uuid)
    onFound({ ...d.info, provider: d.provider })
  }
  addEventListener('eip6963:announceProvider', handler)
  dispatchEvent(new Event('eip6963:requestProvider'))
  // Wallet ancien qui ne parle pas EIP-6963.
  const legacy = (window as unknown as { ethereum?: Eip1193 }).ethereum
  const t = setTimeout(() => {
    if (seen.size === 0 && legacy) {
      onFound({ uuid: 'legacy', name: 'Browser wallet', icon: '', rdns: 'legacy', provider: legacy })
    }
  }, 400)
  return () => {
    removeEventListener('eip6963:announceProvider', handler)
    clearTimeout(t)
  }
}

function utf8Hex(s: string) {
  return '0x' + Array.from(new TextEncoder().encode(s), (b) => b.toString(16).padStart(2, '0')).join('')
}

/** Fait signer `message` (personal_sign). Renvoie la signature et l'adresse (gardée sur
 *  l'appareil, jamais envoyée à Mycel). */
export async function signWith(w: Eip1193, message: string): Promise<{ signature: string; address: string }> {
  const accounts = (await w.request({ method: 'eth_requestAccounts' })) as string[]
  const address = accounts?.[0]
  if (!address) throw new Error('aucun compte dans ce wallet')
  const signature = (await w.request({ method: 'personal_sign', params: [utf8Hex(message), address] })) as string
  return { signature, address }
}

/** Fait envoyer une transaction (recharge en un clic). */
export async function sendTransaction(w: Eip1193, tx: { from: string; to: string; data?: string; value?: string }) {
  return (await w.request({ method: 'eth_sendTransaction', params: [tx] })) as string
}

/** Données d'un `transfer(to, amount)` ERC-20. */
export function erc20TransferData(to: string, amountUnits: bigint): string {
  const addr = to.toLowerCase().replace(/^0x/, '').padStart(64, '0')
  const amt = amountUnits.toString(16).padStart(64, '0')
  return '0xa9059cbb' + addr + amt
}
