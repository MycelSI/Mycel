// Passage d'un compte à un autre (solde de financement → solde privé, ou ancienne → nouvelle
// identité) par des crédits anonymes : la passerelle ne peut pas relier les deux comptes.
//
// Chaque passage est noté sur l'appareil (chiffré) AVANT l'envoi du retrait, avec les secrets
// d'aveuglement : si la réponse se perd ou si l'onglet se ferme, il est repris au prochain tour
// (la passerelle renvoie la même réponse pour le même identifiant, sans débiter de nouveau).
// La note n'est effacée qu'une fois les jetons déposés.
import { client, core, CREDIT_KEYS_FINGERPRINT, errorStatus, type Client } from './core'
import { loadSlot, saveSlot } from './session'

type Transfer = {
  id: string
  /** Jetons de compte : celui qui est débité, celui qui reçoit. */
  from: string
  to: string
  keys: unknown
  blinded: unknown
  pending: unknown
  /** Jetons obtenus (le retrait a abouti) ; il reste à les déposer. */
  tokens?: unknown[]
}

const SLOT = 'transfers'

function requestId() {
  return Array.from(crypto.getRandomValues(new Uint8Array(16)), (b) => b.toString(16).padStart(2, '0')).join('')
}

// Lecture-modification-écriture de la note, une à la fois dans l'onglet.
let queue: Promise<unknown> = Promise.resolve()
function edit(secret: string, f: (t: Transfer[]) => Transfer[]): Promise<void> {
  const next = queue.then(async () => saveSlot(secret, SLOT, f(await loadSlot<Transfer[]>(secret, SLOT, []))))
  queue = next.catch(() => {})
  return next
}

/** Erreur passagère (réseau, limite de débit, panne) : on peut renvoyer la même demande. */
function transient(e: unknown) {
  const s = errorStatus(e)
  return s === undefined || s === 429 || s >= 500
}

async function issue(pay: Client, t: Transfer): Promise<unknown> {
  for (let attempt = 0; ; attempt++) {
    try {
      return await pay.creditsIssue(t.id, t.blinded)
    } catch (e) {
      if (attempt >= 3 || !transient(e)) throw e
      await new Promise((r) => setTimeout(r, 2000 * (attempt + 1)))
    }
  }
}

// Passages en cours dans cet onglet : la reprise ne les touche pas.
const active = new Set<string>()

async function run(secret: string, t: Transfer, oneByOne: boolean) {
  const m = await core()
  if (!t.tokens) {
    const sigs = await issue(await client(t.from), t)
    const tokens = m.finishWithdrawal(t.keys, t.pending, sigs) as unknown[]
    t = { ...t, tokens }
    await edit(secret, (all) => all.map((x) => (x.id === t.id ? t : x)))
  }
  const to = await client(t.to)
  const tokens = t.tokens ?? []
  if (oneByOne) {
    // Reprise : un par un, pour écarter ceux déjà déposés (409).
    for (const tok of tokens) {
      try {
        await to.creditsRedeem(t.to, [tok])
      } catch (e) {
        if (errorStatus(e) !== 409) throw e
      }
    }
  } else {
    for (let i = 0; i < tokens.length; i += 64) {
      await to.creditsRedeem(t.to, tokens.slice(i, i + 64))
    }
  }
  await edit(secret, (all) => all.filter((x) => x.id !== t.id))
}

/** Déplace `cents` du compte `from` vers le compte `to` (jetons de compte). */
export async function transfer(secret: string, from: string, to: string, cents: number) {
  const m = await core()
  const { keys, fingerprint } = await (await client(from)).creditKeys()
  if (fingerprint !== CREDIT_KEYS_FINGERPRINT) {
    throw new Error('Unexpected credit keys: refusing (they could be used to mark your tokens).')
  }
  const prep = m.prepareWithdrawal(keys, cents)
  const t: Transfer = { id: requestId(), from, to, keys, blinded: prep.blinded, pending: prep.pending }
  active.add(t.id)
  try {
    // Sur le disque avant l'envoi.
    await edit(secret, (all) => [...all, t])
    try {
      await run(secret, t, false)
    } catch (e) {
      // Refus définitif avant tout débit (solde insuffisant…) : rien à reprendre.
      if (!transient(e) && errorStatus(e) !== 409) {
        const issued = (await loadSlot<Transfer[]>(secret, SLOT, [])).find((x) => x.id === t.id)?.tokens
        if (!issued) await edit(secret, (all) => all.filter((x) => x.id !== t.id))
      }
      throw e
    }
  } finally {
    active.delete(t.id)
  }
}

/** Reprend les passages interrompus. Renvoie le nombre de passages terminés. */
export async function resumeTransfers(secret: string): Promise<number> {
  const all = await loadSlot<Transfer[]>(secret, SLOT, [])
  let done = 0
  for (const t of all) {
    if (active.has(t.id)) continue
    active.add(t.id)
    try {
      await run(secret, t, true)
      done++
    } catch (e) {
      // Retrait refusé pour de bon (rien n'a été débité) : la note est abandonnée.
      if (!t.tokens && !transient(e)) await edit(secret, (x) => x.filter((y) => y.id !== t.id))
    } finally {
      active.delete(t.id)
    }
  }
  return done
}

/** Dépose sur le compte de discussion des jetons gardés par une ancienne version de l'app. */
export async function redeemTokens(chat: Client, chatToken: string, tokens: unknown[]) {
  for (let i = 0; i < tokens.length; i += 64) {
    await chat.creditsRedeem(chatToken, tokens.slice(i, i + 64))
  }
}
