// Guide de démarrage : montré à la première ouverture d'un compte, et depuis Settings.
import { useState } from 'react'
import { useApp } from '../lib/app'
import { navigate } from '../router'

type Step = { title: string; body: string[]; cta?: { label: string; href: string } }

const steps: Step[] = [
  {
    title: 'Welcome to Mycel',
    body: [
      'Mycel is an AI chat no one can read: not Mycel, not the servers that run the models.',
      'Every message is encrypted on this device for a single machine that has just proved, with Intel and NVIDIA hardware, that it runs official software in a sealed enclave.',
    ],
  },
  {
    title: 'Your account has no email and no password',
    body: [
      'Your wallet signature (or your 12-word phrase) is the key to your account. Mycel never sees your wallet address.',
      'Keep your phrase safe: without it, nobody can recover your account, not even us.',
    ],
  },
  {
    title: 'Chat, privately',
    body: [
      'Type your question and press Send. Auto picks a good-value model for each request, decided on this device.',
      'Each answer shows a green “verified enclave” badge (click it to see the proof) and what it cost.',
      'Your chats are saved on this device only, encrypted. Use the eye icon for a chat that is never saved at all.',
    ],
  },
  {
    title: 'Free answers, then a prepaid balance',
    body: [
      'New accounts get a few free answers every two days.',
      'To keep going, add funds in Billing with USDC, USDG, Zcash or Monero. No card, no name.',
      'Your deposit is added to your balance by itself once the payment confirms. Behind the scenes it passes through anonymous credits, so Mycel cannot link what you paid to what you ask.',
      'Important: each deposit address works once. Never send to an old address again, and never save it in your wallet. For every top-up, get a fresh address from Billing on this site; money sent to a used address after it expires is not credited to your account.',
    ],
    cta: { label: 'Open Billing', href: '/billing' },
  },
  {
    title: 'A few more things',
    body: [
      'Usage shows what you spent, day by day. Models lets you choose which model Auto uses for each kind of task.',
      'API keys let your own programs use your balance. Settings has developer mode, data export and account deletion.',
      'Switch between dark and light mode at the bottom left. You can reopen this guide from Settings.',
    ],
  },
]

export default function Tutorial() {
  const { update } = useApp()
  const [i, setI] = useState(0)
  const step = steps[i]
  const last = i === steps.length - 1
  const close = (href?: string) => {
    update((d) => ({ ...d, tutorialDone: true }))
    if (href) navigate(href)
  }
  return (
    <div className="fixed inset-0 z-50 grid place-items-center bg-night/80 px-6 backdrop-blur-sm" role="dialog" aria-modal="true" aria-labelledby="tour-title">
      <div className="w-full max-w-[520px] rounded-2xl border border-rule bg-deep p-7 shadow-2xl">
        <div className="flex items-center gap-1.5">
          {steps.map((_, k) => (
            <span key={k} className={`h-1 flex-1 rounded-full transition ${k <= i ? 'bg-mint' : 'bg-rule'}`} />
          ))}
        </div>
        <p className="label mt-6">
          Step {i + 1} of {steps.length}
        </p>
        <h2 id="tour-title" className="mt-2 text-2xl font-medium tracking-tight text-ink">
          {step.title}
        </h2>
        <div className="mt-4 space-y-3">
          {step.body.map((p) => (
            <p key={p} className="text-[15px] leading-relaxed text-mute">
              {p}
            </p>
          ))}
        </div>
        <div className="mt-8 flex flex-wrap items-center gap-3">
          {i > 0 && (
            <button type="button" className="btn-ghost" onClick={() => setI(i - 1)}>
              Back
            </button>
          )}
          {step.cta && (
            <button type="button" className="btn-ghost" onClick={() => close(step.cta!.href)}>
              {step.cta.label}
            </button>
          )}
          <button type="button" className="btn ml-auto" onClick={() => (last ? close() : setI(i + 1))}>
            {last ? 'Start chatting' : 'Next'}
          </button>
        </div>
        {!last && (
          <button type="button" className="mt-4 text-[13px] text-faint hover:text-ink" onClick={() => close()}>
            Skip the tour
          </button>
        )}
      </div>
    </div>
  )
}
