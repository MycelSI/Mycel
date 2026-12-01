import { useCallback, useEffect, useState } from 'react'
import { useApp } from '../lib/app'
import { API_URL, errorText } from '../lib/core'

type Key = { id: string; label: string; created_at: number }

export default function Keys() {
  const { chat, toast } = useApp()
  const [keys, setKeys] = useState<Key[] | null>(null)
  const [label, setLabel] = useState('')
  const [fresh, setFresh] = useState<{ key: string; label: string } | null>(null)
  const [busy, setBusy] = useState(false)

  const load = useCallback(async () => {
    try {
      const r = await chat.apiKeys()
      setKeys(r.keys ?? [])
    } catch {
      // Compte pas encore créé (aucun crédit) : aucune clé.
      setKeys([])
    }
  }, [chat])

  useEffect(() => {
    load()
  }, [load])

  const create = async () => {
    setBusy(true)
    try {
      const r = await chat.createApiKey(label.trim())
      setFresh({ key: r.key, label: r.label })
      setLabel('')
      load()
    } catch (e) {
      toast(errorText(e))
    } finally {
      setBusy(false)
    }
  }

  const revoke = async (k: Key) => {
    if (!confirm(`Revoke “${k.label}”? Programs using it will stop working.`)) return
    try {
      await chat.revokeApiKey(k.id)
      load()
    } catch (e) {
      toast(errorText(e))
    }
  }

  return (
    <div className="scroll-thin h-full overflow-y-auto">
      <div className="mx-auto max-w-[900px] px-6 py-10">
        <p className="label">API keys</p>
        <h1 className="mt-3 text-3xl font-medium tracking-tight">Use your balance from code.</h1>
        <p className="mt-3 max-w-2xl text-[15px] leading-relaxed text-mute">
          Each key spends your private balance. Keys can chat and read the balance, but cannot
          create other keys or delete the account. Mycel keeps only a fingerprint: a key is shown
          once.
        </p>

        <div className="card mt-8 flex flex-wrap items-end gap-3 p-5">
          <label className="min-w-[240px] flex-1">
            <span className="label">Name</span>
            <input
              value={label}
              maxLength={40}
              onChange={(e) => setLabel(e.target.value)}
              onKeyDown={(e) => e.key === 'Enter' && label.trim() && create()}
              placeholder="laptop, my-bot, CI…"
              className="field mt-1.5"
            />
          </label>
          <button type="button" className="btn" disabled={busy || !label.trim()} onClick={create}>
            Create key
          </button>
        </div>

        {fresh && (
          <div className="mt-4 rounded-xl border border-mint/30 bg-mint/5 p-5">
            <p className="text-[14px] text-ink">Key “{fresh.label}” — copy it now, it won’t be shown again.</p>
            <div className="mt-3 flex items-center gap-3 rounded-lg border border-rule bg-night px-3 py-2">
              <span className="min-w-0 flex-1 break-all font-mono text-[13px] text-glow">{fresh.key}</span>
              <button
                type="button"
                className="shrink-0 text-[12px] text-faint hover:text-ink"
                onClick={() => {
                  navigator.clipboard.writeText(fresh.key)
                  toast('Key copied.')
                }}
              >
                Copy
              </button>
            </div>
            <button type="button" className="mt-3 text-[13px] text-faint hover:text-ink" onClick={() => setFresh(null)}>
              I saved it
            </button>
          </div>
        )}

        <div className="mt-6 overflow-hidden rounded-xl border border-rule">
          {keys === null && <p className="px-5 py-6 text-[14px] text-faint">Loading…</p>}
          {keys?.length === 0 && <p className="px-5 py-6 text-[14px] text-faint">No keys yet.</p>}
          {keys?.map((k) => (
            <div key={k.id} className="flex items-center gap-4 border-b border-rule/70 px-5 py-3.5 last:border-0">
              <span className="flex-1 text-[14px] text-ink">{k.label}</span>
              <span className="font-mono text-[12px] text-faint">{k.id}</span>
              <span className="w-32 text-right text-[12px] text-faint">{new Date(k.created_at * 1000).toLocaleDateString()}</span>
              <button type="button" className="text-[13px] text-faint hover:text-red-300" onClick={() => revoke(k)}>
                Revoke
              </button>
            </div>
          ))}
        </div>

        <h2 className="mt-12 text-lg font-medium">Using a key</h2>
        <p className="mt-2 text-[14px] leading-relaxed text-mute">
          Messages must be encrypted for a verified enclave before they leave your machine, so calls
          go through the Mycel client rather than a plain HTTP request.
        </p>
        <pre className="scroll-thin mt-4 overflow-x-auto rounded-xl border border-rule bg-deep p-4 font-mono text-[13px] leading-relaxed text-mute">
          {`export MYCEL_GATEWAY_URL=${API_URL}
export MYCEL_TOKEN=mk_…            # your key
mycel models
mycel chat moonshotai/Kimi-K2.6-TEE "Hello"
curl -H "Authorization: Bearer $MYCEL_TOKEN" ${API_URL}/mycel/usage`}
        </pre>
      </div>
    </div>
  )
}
