// Articles « Learn » : comment Mycel fonctionne, de A à Z. Le contenu décrit le code tel qu'il
// est : à mettre à jour quand le code change (pas de promesse qu'il ne tient pas).
import type { ReactNode } from 'react'
import { Link } from '../router'

export type Article = {
  slug: string
  title: string
  summary: string
  minutes: number
  body: () => ReactNode
}

export const articles: Article[] = [
  {
    slug: 'why-mycel-cannot-read-you',
    title: 'Why Mycel can’t read your conversations',
    summary: 'The short version: your message is sealed on your device for one machine, and that machine proves what it is first.',
    minutes: 4,
    body: () => (
      <>
        <p>
          Most AI services promise not to look at your conversations. Mycel is built so that it
          can’t: the message leaves your device already encrypted, and the only key that opens it
          lives inside a sealed computer that nobody — not us, not the company running the hardware —
          can look into.
        </p>
        <h2>Three parties, one key</h2>
        <p>Every message crosses three places:</p>
        <ol>
          <li>
            <strong>Your device.</strong> The app encrypts the message here, with a key that only
            exists for this exchange.
          </li>
          <li>
            <strong>The Mycel relay.</strong> It forwards bytes it cannot decrypt, keeps the API key
            for the compute provider, and counts usage so you can be billed. It writes no log per
            request.
          </li>
          <li>
            <strong>A GPU enclave.</strong> A confidential machine (Intel TDX with NVIDIA GPUs in
            confidential mode) run by <a href="https://chutes.ai" rel="noreferrer">Chutes</a>. Its
            memory is encrypted by the hardware: the operator can unplug it, but not read it.
          </li>
        </ol>
        <p>The answer travels back the same way, encrypted by the enclave for your device only.</p>
        <h2>Proof before trust</h2>
        <p>
          Encryption alone would be useless if the machine at the other end were a fake. So before a
          single byte is sent, the app asks the enclave for a signed hardware report and checks it
          itself: genuine Intel and NVIDIA hardware, up to date, debug mode off, running the exact
          software image Chutes publishes — and holding the very key the message will be encrypted
          for. If any check fails, nothing is sent.
        </p>
        <p>
          <Link href="/learn/how-a-message-travels">How a message travels, step by step →</Link>
        </p>
        <h2>What this does not cover</h2>
        <p>
          Encryption hides what you say. It does not hide that you are talking, when, or roughly how
          much. We list everything Mycel can still see, and what we are doing about it, in{' '}
          <Link href="/learn/what-mycel-can-still-see">What Mycel can still see</Link>.
        </p>
      </>
    ),
  },
  {
    slug: 'how-a-message-travels',
    title: 'How a message travels, from A to Z',
    summary: 'Every step between your keyboard and the model, with the exact cryptography used at each one.',
    minutes: 9,
    body: () => (
      <>
        <p>
          This is the full path of one message, in the order it happens. Nothing here is a plan: it
          is what the code does today.
        </p>
        <h2>1. Your account is a secret you hold</h2>
        <p>
          There is no email and no password. Your account is a long random secret created on your
          device. The relay never stores it: it only keeps its SHA-256 fingerprint next to your
          balance, so finding an account means guessing the secret.
        </p>
        <h2>2. Picking a machine</h2>
        <p>
          You choose a model. Only models running in confidential computing are offered. The app asks
          the relay for the machines currently serving that model, with their public encryption keys
          and one-time nonces.
        </p>
        <h2>3. Checking the machine</h2>
        <p>Each candidate machine must pass every one of these checks, on your device:</p>
        <ul>
          <li>
            <strong>Intel TDX quote.</strong> A report signed through Intel’s certificate chain,
            verified against Intel’s current collateral. The platform must be fully up to date, and
            debug mode must be off.
          </li>
          <li>
            <strong>Bound to this conversation.</strong> The report carries a hash of the nonce and of
            the machine’s encryption key. A report replayed from elsewhere, or for another key, fails.
          </li>
          <li>
            <strong>Official software.</strong> The measurements of the firmware, kernel and system
            (MRTD and RTMR0–3) must match an image published by Chutes. The list is fetched from
            Chutes directly, never through our relay.
          </li>
          <li>
            <strong>Confidential GPUs.</strong> Each NVIDIA GPU proves itself through NVIDIA’s
            attestation service: genuine hardware, expected measurements, secure boot on, debug off,
            same nonce. Our relay forwards each check, so NVIDIA doesn’t see who is verifying what. It
            cannot alter the answer, because the app verifies NVIDIA’s signatures with public keys it
            downloads from NVIDIA itself, at most once an hour.
          </li>
          <li>
            <strong>Fresh.</strong> When proofs are shared between users, their nonce comes from a
            public randomness beacon (drand, the League of Entropy). The app checks the beacon’s
            signature and rejects anything older than ten minutes.
          </li>
        </ul>
        <p>
          The rule is strict: the app only encrypts to a machine that has just passed all of the
          above. <Link href="/learn/verifying-the-machine">More on attestation →</Link>
        </p>
        <h2>4. Sealing the message</h2>
        <p>
          The app encapsulates a fresh key to the machine’s public key with <code>ML-KEM-768</code>,
          a post-quantum algorithm standardised by NIST. It derives the session keys with{' '}
          <code>HKDF-SHA256</code> and encrypts the request with <code>ChaCha20-Poly1305</code>. Only
          the enclave holding the matching private key can open it.
        </p>
        <h2>5. Through the relay</h2>
        <p>
          The relay receives an opaque blob. It attaches the provider’s API key, checks your balance
          and forwards it. Answers always come back as a stream, and the relay meters usage by
          counting encrypted chunks and request sizes — that is enough to bill fairly, without
          reading anything. Once an hour it reconciles its counts with the provider’s own figures.
        </p>
        <h2>6. Inside the enclave</h2>
        <p>
          The machine decrypts the request in encrypted memory, runs the model, and encrypts every
          piece of the answer for your device as it is generated.
        </p>
        <h2>7. Back on your device</h2>
        <p>
          The app decrypts each piece as it arrives. At the end, the relay adds your remaining
          balance in clear — the only thing in the stream it can read, because it wrote it.
        </p>
        <h2>8. Paying for it</h2>
        <p>
          Payments go to a deposit address created for that one payment. The account that pays can
          then turn its balance into anonymous credits and hand them to a different account, so
          payment and conversations are not linked.{' '}
          <Link href="/learn/anonymous-credits">How anonymous credits work →</Link>
        </p>
      </>
    ),
  },
  {
    slug: 'verifying-the-machine',
    title: 'Verifying the machine: Intel TDX, NVIDIA GPUs and the official image',
    summary: 'Remote attestation, explained: what a hardware report proves, and what the app checks before it trusts one.',
    minutes: 7,
    body: () => (
      <>
        <p>
          “Confidential computing” means a machine whose memory is encrypted by the processor, so
          that even its owner cannot read what runs inside. That only helps you if you can tell such
          a machine apart from an ordinary one pretending. Remote attestation is how.
        </p>
        <h2>A report signed by the hardware</h2>
        <p>
          An Intel TDX machine can produce a <strong>quote</strong>: a report describing exactly what
          it booted, signed with a key that chains up to Intel. Nobody can forge it without breaking
          Intel’s hardware keys. The app verifies that chain, checks that the platform’s security
          patches are current (TCB status “UpToDate”), and that debug mode is off — a debuggable
          enclave can be read from outside.
        </p>
        <h2>Measurements: which software is running</h2>
        <p>
          The quote contains measurements: hashes of the firmware (<code>MRTD</code>) and of every
          stage of the boot (<code>RTMR0</code> to <code>RTMR3</code>). Change one byte of the
          system and the hashes change. Chutes publishes the measurements of its official images;
          the app fetches that list directly from Chutes and refuses any machine that doesn’t match
          one of them. A copy of the list is built into the app as a fallback.
        </p>
        <h2>Binding: this machine, this key, now</h2>
        <p>
          A valid report proves a machine is genuine — not that it is the one you are talking to. So
          the report includes a field the machine fills with the hash of your nonce and of its
          encryption key. The app recomputes it. If someone relays a real report from another machine,
          or swaps the key, the hashes no longer match.
        </p>
        <h2>The GPUs</h2>
        <p>
          The model runs on NVIDIA GPUs in confidential mode, which have their own attestation. Each
          GPU’s evidence is checked by NVIDIA’s attestation service, which returns tokens signed with
          ES384. The app verifies those signatures against NVIDIA’s published keys, then checks the
          claims: genuine GPU, expected driver and firmware measurements, secure boot on, debug off,
          and the same nonce as the CPU report.
        </p>
        <h2>Shared proofs, kept fresh</h2>
        <p>
          Producing a report takes time, and the provider limits how often it can be asked. So the
          relay requests one proof per model every few minutes and shares it. To prove such a shared
          proof is recent, its nonce is a round of drand, a public randomness beacon run by
          independent organisations. The app checks drand’s BLS signature and refuses proofs older
          than ten minutes.
        </p>
        <h2>What you still trust</h2>
        <p>
          Attestation moves trust; it doesn’t remove it. You rely on Intel and NVIDIA’s hardware
          doing what it claims, and on the published image being what Chutes says it is. Those are
          much narrower assumptions than trusting a company’s privacy policy — but they are
          assumptions, and you should know them.
        </p>
      </>
    ),
  },
  {
    slug: 'anonymous-credits',
    title: 'Paying without being known: anonymous credits',
    summary: 'One-time deposit addresses, private coins, and blind signatures that separate the account that pays from the one that talks.',
    minutes: 6,
    body: () => (
      <>
        <p>
          End-to-end encryption hides your words. But if the account you chat with is the same one
          that paid from your wallet, payment records could still say who is talking. Mycel separates
          the two.
        </p>
        <h2>No identity at the door</h2>
        <p>
          You never give an email, a name or a phone number. An account is a random secret you hold.
          To top it up, the app asks for a quote and receives a deposit address created for that
          single payment, plus the exact amount. It can be paid from any wallet or exchange.
        </p>
        <h2>Ways to pay</h2>
        <ul>
          <li>
            <strong>USDC</strong> on Ethereum, or <strong>USDG</strong> on Robinhood Chain, sent
            straight to the one-time address.
          </li>
          <li>
            <strong>Zcash</strong> or <strong>Monero</strong>: an exchange service converts them and
            delivers USDC to that same address. Mycel never holds either coin, and keeps neither the
            exchange id nor your address.
          </li>
        </ul>
        <p>Fees are shown before you pay. A quote whose exchange fees exceed 5% is refused.</p>
        <h2>Blind signatures</h2>
        <p>
          Your balance can be turned into credits that Mycel cannot trace. The app creates random
          tokens on your device, <em>blinds</em> them (multiplies them by a secret factor) and sends
          them to be signed; Mycel debits your account and signs without seeing the tokens. Back on
          your device the blinding is removed, leaving valid signed tokens Mycel has never seen.
        </p>
        <p>
          Later, the tokens are handed to a brand-new account. Mycel checks each signature and
          records the token as spent, so it can’t be used twice — but it cannot tell which payment
          it came from. The scheme is RSA blind signatures as standardised in RFC 9474, the same
          family used by Privacy Pass.
        </p>
        <h2>Same rules for everyone</h2>
        <p>
          A dishonest server could try to sign your tokens with a key it uses only for you, to
          recognise them later. To prevent that, the fingerprint of Mycel’s signing keys is published,
          and the app refuses keys that don’t match it.
        </p>
        <h2>Timing still matters</h2>
        <p>
          If you withdraw $13.37 and an account receives $13.37 a second later, the amounts and the
          timing tell the story. That is why the Mycel app is being built to redeem credits later,
          and in round amounts.
        </p>
      </>
    ),
  },
  {
    slug: 'what-mycel-can-still-see',
    title: 'What Mycel can still see',
    summary: 'An honest list of the metadata that remains visible today, and what is being built to reduce it.',
    minutes: 5,
    body: () => (
      <>
        <p>
          A privacy tool that claims to hide everything is either lying or hasn’t looked closely.
          Here is what remains visible today, and who can see it.
        </p>
        <h2>The Mycel relay sees</h2>
        <ul>
          <li>That an account is making requests, when, to which model, and roughly how large they are.</li>
          <li>The account’s balance, and the amounts and times of deposits, credit withdrawals and redemptions.</li>
          <li>
            Your IP address. Access through the Nym mixnet is planned so that it doesn’t; until then,
            a VPN or Tor helps.
          </li>
        </ul>
        <p>It does not see your messages, the answers, or which payment funded a given conversation.</p>
        <h2>Public verification data</h2>
        <p>
          To check the machines, your device downloads public data directly from its source: Intel’s
          certificate status (through Phala’s mirror), NVIDIA’s signing keys, Chutes’ list of
          official images and the drand randomness beacon. Those services can see your IP address
          when that happens — not what you ask, and not which conversation it is for. Downloads are
          cached so they happen rarely; Nym access will hide them too.
        </p>
        <h2>The compute provider sees</h2>
        <p>
          Requests coming from the Mycel relay — not from you — with the model and token counts. The
          content is encrypted for the enclave, and the enclave’s memory is protected from the
          operator by the hardware.
        </p>
        <h2>Things you are trusting</h2>
        <ul>
          <li>Intel’s and NVIDIA’s confidential-computing hardware.</li>
          <li>That the official image Chutes publishes does what it says.</li>
          <li>
            The web app itself: like any website, its code is delivered by our server on each visit.
            Reproducible builds with published fingerprints, and a desktop app or browser extension
            for stronger guarantees, are on the roadmap.
          </li>
        </ul>
        <h2>Being worked on</h2>
        <ul>
          <li>Access through the Nym mixnet, hiding IP addresses from the relay.</li>
          <li>Padding requests to fixed sizes, so length says less about content.</li>
          <li>Public source code and reproducible builds.</li>
          <li>A network of community relays, so no single operator carries all the traffic.</li>
        </ul>
        <p>
          <Link href="/soon">See what’s coming →</Link>
        </p>
      </>
    ),
  },
]

export function findArticle(slug: string) {
  return articles.find((a) => a.slug === slug)
}
