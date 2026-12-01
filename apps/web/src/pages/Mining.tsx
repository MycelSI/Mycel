// Réseau de relais : prévu, pas encore ouvert. Aucune promesse de rémunération ici tant que
// le cadre juridique n'est pas validé.
const steps = [
  ['Your message', 'Encrypted on your device for a verified enclave.'],
  ['Mixnet', 'Hides when and from where you send it.'],
  ['Mycel relays', 'Ordinary computers forward sealed packets. They never see the content.'],
  ['Gateway → enclave', 'Only the attested enclave can decrypt and answer.'],
]

export default function Mining() {
  return (
    <div className="scroll-thin h-full overflow-y-auto">
      <div className="mx-auto max-w-[820px] px-6 py-10">
        <p className="label">Relays</p>
        <h1 className="mt-3 text-3xl font-medium tracking-tight">Run a relay. Not open yet.</h1>
        <p className="mt-3 text-[15px] leading-relaxed text-mute">
          Mycel will let anyone run a relay on an ordinary computer. Relays carry encrypted traffic
          so that no single party sees both who you are and what you ask. Your computer never runs
          the AI and never reads a message.
        </p>
        <ol className="mt-8 space-y-px overflow-hidden rounded-xl border border-rule bg-rule">
          {steps.map(([t, d], i) => (
            <li key={t} className="flex gap-4 bg-night p-5">
              <span className="font-mono text-[13px] text-mint">{String(i + 1).padStart(2, '0')}</span>
              <span>
                <span className="block text-[14px] text-ink">{t}</span>
                <span className="block text-[13px] text-faint">{d}</span>
              </span>
            </li>
          ))}
        </ol>
        <p className="mt-8 text-[14px] leading-relaxed text-mute">
          How relays will be measured and rewarded is still being worked out. Nothing here is an
          offer. Follow{' '}
          <a href="https://x.com/Mycelsi" className="text-ink underline decoration-faint underline-offset-4 hover:decoration-mint">
            @Mycelsi
          </a>{' '}
          to hear when relays open.
        </p>
      </div>
    </div>
  )
}
