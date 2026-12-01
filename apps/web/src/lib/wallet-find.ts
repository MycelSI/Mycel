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

/** Chaînes que l'app peut demander d'ajouter au wallet s'il ne les connaît pas. */
const chains: Record<number, { chainName: string; rpcUrls: string[]; nativeCurrency: { name: string; symbol: string; decimals: number } }> = {
  4663: {
    chainName: 'Robinhood Chain',
    rpcUrls: ['https://rpc.mainnet.chain.robinhood.com'],
    nativeCurrency: { name: 'Ether', symbol: 'ETH', decimals: 18 },
  },
}

/** Ouvre le wallet (déverrouillage, connexion du site) et renvoie le compte actif. */
export async function activeAccount(w: WalletInfo): Promise<string> {
  const accounts = (await w.provider.request({ method: 'eth_requestAccounts' })) as string[]
  if (!accounts?.[0]) throw new Error('No account in this wallet.')
  return accounts[0]
}

/** Met le wallet sur la bonne chaîne, seulement si besoin, et l'ajoute s'il ne la connaît pas. */
export async function switchChain(w: WalletInfo, chainId: number) {
  const hex = '0x' + chainId.toString(16)
  const current = (await w.provider.request({ method: 'eth_chainId' })) as string
  if (parseInt(current, 16) === chainId) return
  try {
    await w.provider.request({ method: 'wallet_switchEthereumChain', params: [{ chainId: hex }] })
  } catch (e) {
    const code = (e as { code?: number })?.code
    const extra = chains[chainId]
    if (code !== 4902 || !extra) throw e
    await w.provider.request({ method: 'wallet_addEthereumChain', params: [{ chainId: hex, ...extra }] })
  }
}
