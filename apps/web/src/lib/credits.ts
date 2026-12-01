// Passage du solde de financement (compte « pay ») au solde privé (compte « chat ») par des
// crédits anonymes : la passerelle ne peut pas relier les deux comptes.
import { core, CREDIT_KEYS_FINGERPRINT, type Client } from './core'
import type { LocalData } from './data'

function requestId() {
  return Array.from(crypto.getRandomValues(new Uint8Array(16)), (b) => b.toString(16).padStart(2, '0')).join('')
}

/** Retire `cents` du compte qui paie en jetons anonymes. Les jetons sont confiés à `keep`
 *  (enregistrés sur l'appareil) avant d'être déposés, pour qu'une coupure ne les perde pas. */
export async function withdrawTokens(pay: Client, cents: number): Promise<unknown[]> {
  const m = await core()
  const { keys, fingerprint } = await pay.creditKeys()
  if (fingerprint !== CREDIT_KEYS_FINGERPRINT) {
    throw new Error('Unexpected credit keys: refusing (they could be used to mark your tokens).')
  }
  const prep = m.prepareWithdrawal(keys, cents)
  const id = requestId()
  let sigs: unknown
  for (let attempt = 0; ; attempt++) {
    try {
      sigs = await pay.creditsIssue(id, prep.blinded)
      break
    } catch (e) {
      // Même demande renvoyée sans risque : la passerelle ne débite qu'une fois.
      if (attempt >= 3) throw e
      await new Promise((r) => setTimeout(r, 2000 * (attempt + 1)))
    }
  }
  return m.finishWithdrawal(keys, prep.pending, sigs) as unknown[]
}

/** Dépose les jetons sur le compte de discussion. */
export async function redeemTokens(chat: Client, chatToken: string, tokens: unknown[]) {
  for (let i = 0; i < tokens.length; i += 64) {
    await chat.creditsRedeem(chatToken, tokens.slice(i, i + 64))
  }
}

/** Retrait puis dépôt, avec les jetons gardés sur l'appareil entre les deux. */
export async function moveToPrivate(
  pay: Client,
  chat: Client,
  chatToken: string,
  cents: number,
  update: (f: (d: LocalData) => LocalData) => void,
) {
  const tokens = await withdrawTokens(pay, cents)
  update((d) => ({ ...d, pendingTokens: [...d.pendingTokens, ...tokens] }))
  await redeemTokens(chat, chatToken, tokens)
  update((d) => ({ ...d, pendingTokens: d.pendingTokens.filter((t) => !tokens.includes(t)) }))
}
