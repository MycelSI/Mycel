import { useState } from 'react'
import { useApp } from '../lib/app'
import { errorStatus, errorText, ON_ONION, ONION_URL } from '../lib/core'
import { transfer } from '../lib/credits'
import { emptyData } from '../lib/data'
import { backToSavedNetwork, directThisTab, setNetMode, useNet } from '../lib/network'
import { usd } from '../lib/models'
import { accountsOf, wipeLocal } from '../lib/session'
import { signWith } from '../lib/wallet'
import { findWallet } from '../lib/wallet-find'

function Row({ title, hint, children }: { title: string; hint: string; children: React.ReactNode }) {
  return (
    <div className="flex flex-wrap items-center gap-4 p-5">
      <span className="min-w-[240px] flex-1">
        <span className="block text-[14px] text-ink">{title}</span>
        <span className="block text-[12px] leading-relaxed text-faint">{hint}</span>
      </span>
      {children}
    </div>
  )
}

export default function Settings() {
  const app = useApp()
  const { session, data, update, chat, pay, accounts, balances, setSession, logout, toast } = app
  const [busy, setBusy] = useState('')
  const net = useNet()
  const [confirmText, setConfirmText] = useState('')
  const [deleting, setDeleting] = useState(false)

  const exportData = () => {
    const blob = new Blob([JSON.stringify({ conversations: data.conversations, usage: data.usage, settings: data.settings }, null, 2)], {
      type: 'application/json',
    })
    const a = document.createElement('a')
    a.href = URL.createObjectURL(blob)
    a.download = `mycel-${new Date().toISOString().slice(0, 10)}.json`
    a.click()
    URL.revokeObjectURL(a.href)
  }

  // Nouvelle identité de discussion : le solde passe par des crédits anonymes, donc
  // l'ancienne et la nouvelle ne sont pas reliées côté Mycel.
  const newIdentity = async () => {
    if (!balances.known) {
      // Solde pas encore lu : on ne saurait pas combien déplacer, il serait perdu.
      toast('Your balance is still loading. Try again in a moment.')
      return
    }
    if (!confirm('Start a new chat identity? Your balance moves with it through anonymous credits.')) return
    setBusy('identity')
    const next = { ...session, chatIndex: session.chatIndex + 1 }
    try {
      // Solde relu juste avant : une clé d'API a pu dépenser depuis le dernier affichage.
      const cents = Math.floor(Number((await chat.usage()).balance_usd ?? 0) * 100)
      if (cents > 0) {
        const nextChatToken = (await accountsOf(next)).chat
        try {
          await transfer(session.secret, accounts.chat, nextChatToken, cents)
        } catch (e) {
          // Retrait refusé : rien n'a bougé, l'identité ne change pas. Sinon (dépôt coupé), le
          // passage est noté sur l'appareil et repris tout seul : on peut changer d'identité.
          if (errorStatus(e) !== undefined && errorStatus(e)! < 500 && errorStatus(e) !== 429) throw e
        }
      }
      setSession(next)
      toast('New chat identity ready.')
    } catch (e) {
      toast(`Not changed: ${errorText(e)}`)
    } finally {
      setBusy('')
    }
  }

  const deleteAccount = async () => {
    setBusy('delete')
    try {
      if (session.kind === 'wallet') {
        const w = await findWallet(session.walletName)
        if (!w) throw new Error('Wallet not found in this browser.')
        const { address } = await signWith(w.provider, `Delete my Mycel account.\n\nThis cannot be undone.\n${new Date().toISOString()}`)
        if (session.address && address.toLowerCase() !== session.address.toLowerCase()) {
          throw new Error('Signed with a different wallet account.')
        }
      } else if (confirmText !== 'DELETE') {
        throw new Error('Type DELETE to confirm.')
      }
      for (const c of [chat, pay]) {
        try {
          await c.deleteAccount()
        } catch (e) {
          // 401/404 : ce compte n'a jamais été créé.
          const s = errorStatus(e)
          if (s !== 401 && s !== 404) throw e
        }
      }
      await wipeLocal(session.secret)
      if (session.address) localStorage.removeItem('mycel.wallet.' + session.address.toLowerCase())
      logout()
    } catch (e) {
      toast(errorText(e))
      setBusy('')
    }
  }

  return (
    <div className="scroll-thin h-full overflow-y-auto">
      <div className="mx-auto max-w-[820px] px-6 py-10">
        <p className="label">Settings</p>
        <h1 className="mt-3 text-3xl font-medium tracking-tight">Your account lives on your side.</h1>

        <h2 className="mt-10 text-lg font-medium">Account</h2>
        <div className="card mt-4 divide-y divide-rule/70">
          <Row
            title={session.kind === 'wallet' ? `${session.walletName ?? 'Wallet'} · ${session.address?.slice(0, 6)}…${session.address?.slice(-4)}` : 'Recovery phrase'}
            hint={
              session.kind === 'wallet'
                ? 'Your account key is derived from a signature. The address is never sent to Mycel.'
                : 'Your 12 words are the only way back into this account.'
            }
          >
            <button type="button" className="btn-ghost" onClick={logout}>
              Log out
            </button>
          </Row>
          <Row
            title={`Fresh start (optional) · identity #${session.chatIndex}`}
            hint="Your chats are already billed to an account Mycel cannot link to your payments: nothing to do. Use this only if you want to cut ties with your past usage too (for example after sharing an API key). Your balance moves over through anonymous credits, your old API keys stop working, and your saved chats stay on this device."
          >
            <button type="button" className="btn-ghost" disabled={!!busy} onClick={newIdentity}>
              {busy === 'identity' ? 'Moving…' : 'Start fresh'}
            </button>
          </Row>
        </div>

        <h2 className="mt-10 text-lg font-medium">Network privacy</h2>
        <div className="card mt-4 divide-y divide-rule/70">
          {ON_ONION ? (
            <Row
              title="Connected through Tor"
              hint="You are on the Mycel onion address: nobody sees both your IP address and that you use Mycel — not Mycel, not your provider."
            >
              <span className="flex items-center gap-2 text-[13px] text-mint">
                <span className="size-1.5 rounded-full bg-mint" /> IP hidden
              </span>
            </Row>
          ) : (
            <>
              {directThisTab() && (
                <Row
                  title="Direct connection, this tab only"
                  hint="You chose to continue without Tor: Mycel sees your IP address while this tab is open. Next time, Mycel connects through Tor again."
                >
                  <button type="button" className="btn px-4 py-1.5" onClick={backToSavedNetwork}>
                    Use Tor again
                  </button>
                </Row>
              )}
              {(
                [
                  ['tor', 'Tor, in this page (recommended)', 'Every request goes through the Tor network, opened right here: Mycel only sees a Tor exit, never your IP address. Adds about a second per request.'],
                  ['nym', 'Nym mixnet (experimental)', 'Every request goes through the Nym mixnet. Slow and unreliable for now: an answer can take minutes, or fail.'],
                  ['direct', 'Direct connection (this tab only)', 'Fastest, less private: Mycel never logs or keeps IP addresses, but its server sees yours while this tab is open. Next time, Mycel connects through Tor again.'],
                ] as const
              ).map(([mode, title, hint]) => (
                <Row key={mode} title={title} hint={hint}>
                  {net.mode === mode ? (
                    <span className={`flex items-center gap-2 text-[13px] ${net.state === 'failed' ? 'text-red-300' : 'text-mint'}`}>
                      <span className={`size-1.5 rounded-full ${net.state === 'failed' ? 'bg-red-300' : 'bg-mint'}`} />
                      {mode === 'direct'
                        ? 'In use'
                        : net.state === 'ready'
                          ? 'Connected · IP hidden'
                          : net.state === 'failed'
                            ? 'Unreachable'
                            : 'Connecting…'}
                    </span>
                  ) : (
                    <button type="button" className="btn-ghost px-4 py-1.5" onClick={() => setNetMode(mode)}>
                      Use
                    </button>
                  )}
                </Row>
              ))}
              {ONION_URL && (
                <Row title="Onion address" hint="With Tor Browser, open Mycel at its onion address: the whole app, not only its requests, stays inside Tor.">
                  <button
                    type="button"
                    className="btn-ghost max-w-full truncate px-3 py-1.5 font-mono text-[12px]"
                    title="Copy the onion address"
                    onClick={() => {
                      navigator.clipboard.writeText(ONION_URL)
                      toast('Onion address copied. Open it in Tor Browser.')
                    }}
                  >
                    {ONION_URL.replace('http://', '')}
                  </button>
                </Row>
              )}
            </>
          )}
        </div>

        <h2 className="mt-10 text-lg font-medium">App</h2>
        <div className="card mt-4 divide-y divide-rule/70">
          <Row title="Developer mode" hint="Show token counts and the raw attestation report under each answer.">
            <button
              type="button"
              role="switch"
              aria-checked={data.settings.devMode}
              onClick={() => update((d) => ({ ...d, settings: { ...d.settings, devMode: !d.settings.devMode } }))}
              className={`relative h-6 w-11 rounded-full border transition ${data.settings.devMode ? 'border-mint/50 bg-mint/20' : 'border-rule bg-night'}`}
            >
              <span className={`absolute top-0.5 size-4.5 rounded-full transition-all ${data.settings.devMode ? 'left-[22px] bg-mint' : 'left-0.5 bg-faint'}`} />
            </button>
          </Row>
          <Row title="Getting started guide" hint="Walk through how Mycel works again, from your account to your first deposit.">
            <button type="button" className="btn-ghost" onClick={() => update((d) => ({ ...d, tutorialDone: false }))}>
              Show guide
            </button>
          </Row>
          <Row title="Export your data" hint={`${data.conversations.length} chats and ${data.usage.length} usage entries, as JSON.`}>
            <button type="button" className="btn-ghost" onClick={exportData}>
              Export
            </button>
          </Row>
          <Row title="Erase this device" hint="Removes saved chats, usage and settings from this browser. Your balance is not touched.">
            <button
              type="button"
              className="btn-ghost"
              onClick={() => {
                if (confirm('Erase all chats and settings stored in this browser?')) update(() => emptyData)
              }}
            >
              Erase
            </button>
          </Row>
        </div>

        <h2 className="mt-10 text-lg font-medium text-red-300">Delete account</h2>
        <div className="mt-4 rounded-xl border border-red-400/25 p-5">
          <p className="text-[14px] leading-relaxed text-mute">
            Deletes your chat and funding accounts at Mycel, their API keys, and everything stored in
            this browser. The remaining {usd(balances.chat + balances.pay)} is lost. Move it to a new
            identity first if you want to keep it.
          </p>
          {!deleting ? (
            <button type="button" className="btn-ghost mt-4 hover:border-red-400/50 hover:text-red-300" onClick={() => setDeleting(true)}>
              Delete my account…
            </button>
          ) : (
            <div className="mt-4 flex flex-wrap items-center gap-3">
              {session.kind === 'phrase' && (
                <input value={confirmText} onChange={(e) => setConfirmText(e.target.value)} placeholder="Type DELETE" className="field w-40 font-mono" />
              )}
              <button
                type="button"
                className="btn bg-red-300 hover:bg-red-200"
                disabled={!!busy || (session.kind === 'phrase' && confirmText !== 'DELETE')}
                onClick={deleteAccount}
              >
                {busy === 'delete' ? 'Deleting…' : session.kind === 'wallet' ? 'Sign to delete' : 'Delete forever'}
              </button>
              <button type="button" className="btn-ghost" onClick={() => setDeleting(false)}>
                Cancel
              </button>
            </div>
          )}
        </div>
      </div>
    </div>
  )
}
