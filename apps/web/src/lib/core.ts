// Le cœur Rust (WebAssembly) : vérification des enclaves, chiffrement, comptes, crédits.
import init, * as mycel from '../wasm/mycel_web'
import wasmUrl from '../wasm/mycel_web_bg.wasm?url'

export const API_URL = 'https://api.mycels.xyz'
export const SITE_URL = 'https://mycels.xyz'
/** Empreinte publiée des clés des crédits anonymes (README du dépôt). */
export const CREDIT_KEYS_FINGERPRINT = '8f2b1eb3c205c6f566c0ef136fd7e3fcd04bb9c885dd438b34f51e9c62b5632d'

let ready: Promise<typeof mycel> | null = null

export function core(): Promise<typeof mycel> {
  ready ??= init({ module_or_path: wasmUrl }).then(() => mycel)
  return ready
}

export type Client = mycel.MycelClient

export async function client(token: string): Promise<Client> {
  const m = await core()
  return new m.MycelClient(API_URL, token)
}

/** Message d'erreur lisible depuis une erreur du cœur (« réponse 402 de … : {"detail": …} »). */
export function errorText(e: unknown): string {
  const raw = e instanceof Error ? e.message : String(e)
  const detail = raw.match(/"detail":"([^"]+)"/)?.[1]
  return detail ?? raw
}

export function errorStatus(e: unknown): number | undefined {
  const raw = e instanceof Error ? e.message : String(e)
  const m = raw.match(/réponse (\d{3})/)
  return m ? Number(m[1]) : undefined
}
