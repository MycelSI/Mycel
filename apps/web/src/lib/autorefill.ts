// Recharge automatique (facultative) : le wallet autorise le contrat MycelAutoRefill à prélever
// de l'USDC dans des limites qu'il fixe lui-même, et se relie au compte qui paie par une
// signature. Mycel ne peut prélever que vers ses propres adresses de dépôt, dans ces limites.
import { API_URL, errorText } from './core'
import { signWith, type Eip1193 } from './wallet'
import { activeAccount, switchChain } from './wallet-find'
import type { WalletInfo } from './wallet'

type Info = { contract: string; chain_id: number; token: string; message: string }

async function api<T>(token: string, path: string, body?: unknown): Promise<T> {
  const r = await fetch(API_URL + path, {
    method: body === undefined ? 'GET' : 'POST',
    headers: { Authorization: `Bearer ${token}`, ...(body === undefined ? {} : { 'Content-Type': 'application/json' }) },
    body: body === undefined ? undefined : JSON.stringify(body),
  })
  const text = await r.text()
  if (!r.ok) {
    let detail = text
    try {
      detail = JSON.parse(text).detail ?? text
    } catch {
      /* texte brut */
    }
    throw new Error(`réponse ${r.status} : {"detail":"${detail}"}`)
  }
  return JSON.parse(text) as T
}

const word = (hex: string) => hex.replace(/^0x/, '').toLowerCase().padStart(64, '0')
const num = (n: bigint) => n.toString(16).padStart(64, '0')

/** Unités USDC (6 décimales) d'un montant en dollars, avec ~5 % de marge pour les frais. */
export function unitsWithFees(dollars: number): bigint {
  return BigInt(Math.ceil(dollars * 1.05 * 1e6))
}

async function sendAndWait(w: Eip1193, from: string, to: string, data: string) {
  const hash = (await w.request({ method: 'eth_sendTransaction', params: [{ from, to, data }] })) as string
  for (let i = 0; i < 120; i++) {
    const receipt = (await w.request({ method: 'eth_getTransactionReceipt', params: [hash] })) as { status?: string } | null
    if (receipt?.status) {
      if (receipt.status !== '0x1') throw new Error('Transaction failed on-chain.')
      return hash
    }
    await new Promise((r) => setTimeout(r, 3000))
  }
  throw new Error('Transaction still pending after 6 minutes. Check your wallet.')
}

/** Active la recharge : autorisation USDC, règle sur le contrat, puis lien signé. */
export async function enableAutoRefill(
  w: WalletInfo,
  payToken: string,
  perRefill: number,
  maxPerDay: number,
  step: (s: string) => void,
) {
  const info = await api<Info>(payToken, '/mycel/autorefill')
  const address = await activeAccount(w)
  await switchChain(w, info.chain_id)
  const maxPerPull = unitsWithFees(perRefill)
  const periodCap = unitsWithFees(Math.max(maxPerDay, perRefill))
  // Autorisation bornée : trente jours au plafond quotidien. Le contrat applique de toute façon
  // les limites de la règle.
  step('1/3 · Allow the contract to spend USDC (approve in your wallet)')
  await sendAndWait(w.provider, address, info.token, '0x095ea7b3' + word(info.contract) + num(periodCap * 30n))
  step('2/3 · Save your limits on-chain (confirm in your wallet)')
  await sendAndWait(
    w.provider,
    address,
    info.contract,
    '0x4d2a905f' + word(info.token) + num(maxPerPull) + num(periodCap) + num(86_400n) + num(3_600n),
  )
  step('3/3 · Link this wallet to your funding account (signature, no fee)')
  const { signature } = await signWith(w.provider, info.message)
  await api(payToken, '/mycel/autorefill/link', { wallet: address, signature })
  return address
}

/** Coupe tout : règle effacée sur le contrat, autorisation remise à zéro, lien retiré. */
export async function disableAutoRefill(w: WalletInfo, address: string, payToken: string, step: (s: string) => void) {
  const info = await api<Info>(payToken, '/mycel/autorefill').catch(() => null)
  if (info) {
    await switchChain(w, info.chain_id)
    step('1/2 · Remove your rule from the contract (confirm in your wallet)')
    await sendAndWait(w.provider, address, info.contract, '0xb6549f75')
    step('2/2 · Reset the USDC allowance to zero (confirm in your wallet)')
    await sendAndWait(w.provider, address, info.token, '0x095ea7b3' + word(info.contract) + num(0n))
  }
  await api(payToken, '/mycel/autorefill/unlink', { wallet: address }).catch(() => {})
}

export type PullQuote = { invoice: string; credit_usd: number; tx: string }

/** Demande un prélèvement (le solde privé est bas). */
export function pullRefill(payToken: string, wallet: string, creditUsd: number) {
  return api<PullQuote>(payToken, '/mycel/autorefill/pull', { wallet, credit_usd: creditUsd })
}

export { errorText }
