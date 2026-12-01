// Retrouve le wallet de la session (le fournisseur ne se garde pas d'une page à l'autre).
import { discoverWallets, type WalletInfo } from './wallet'

export function findWallet(name?: string): Promise<WalletInfo | undefined> {
  return new Promise((resolve) => {
    const found: WalletInfo[] = []
    const stop = discoverWallets((w) => found.push(w))
    setTimeout(() => {
      stop()
      resolve(found.find((w) => w.name === name) ?? found[0])
    }, 500)
  })
}

/** Bascule le wallet sur la bonne chaîne avant un paiement. */
export async function switchChain(w: WalletInfo, chainId: number) {
  await w.provider.request({ method: 'wallet_switchEthereumChain', params: [{ chainId: '0x' + chainId.toString(16) }] })
}
