// Fichiers joints : lus sur l'appareil, puis chiffrés avec le message comme le reste. Rien
// n'est envoyé ailleurs qu'à l'enclave.
import type { Attachment } from './data'

/** Texte gardé par fichier (environ 100 000 tokens) : au-delà, la fin est coupée. */
const MAX_CHARS = 400_000
const MAX_FILE_BYTES = 25 * 1024 * 1024
/** Côté le plus long d'une image envoyée : assez pour lire du texte, léger à chiffrer et garder. */
const IMAGE_SIDE = 1568

const TEXT_EXT =
  /\.(txt|md|markdown|csv|tsv|json|jsonl|xml|html?|css|scss|js|jsx|mjs|cjs|ts|tsx|py|rs|go|java|kt|swift|c|h|cc|cpp|hpp|cs|rb|php|pl|lua|r|sql|sh|bash|zsh|ps1|bat|toml|ya?ml|ini|cfg|conf|env|log|tex|srt|vtt|sol|vue|svelte|dart|scala|ex|exs|hs|ml|zig|nim|proto|graphql|gql|dockerfile|makefile|gitignore)$/i

function isText(f: File) {
  return f.type.startsWith('text/') || /json|xml|javascript|typescript|x-sh|yaml|toml|sql/.test(f.type) || TEXT_EXT.test(f.name)
}

function clip(text: string): { text: string; truncated: boolean } {
  return text.length > MAX_CHARS ? { text: text.slice(0, MAX_CHARS), truncated: true } : { text, truncated: false }
}

async function pdfText(f: File): Promise<string> {
  const pdfjs = await import('pdfjs-dist')
  const worker = await import('pdfjs-dist/build/pdf.worker.min.mjs?url')
  pdfjs.GlobalWorkerOptions.workerSrc = worker.default
  const task = pdfjs.getDocument({ data: new Uint8Array(await f.arrayBuffer()) })
  const doc = await task.promise
  const pages: string[] = []
  let total = 0
  for (let i = 1; i <= doc.numPages && total < MAX_CHARS; i++) {
    const content = await (await doc.getPage(i)).getTextContent()
    const text = content.items
      .map((it) => ('str' in it ? it.str + (it.hasEOL ? '\n' : '') : ''))
      .join('')
      .trim()
    pages.push(`--- Page ${i} ---\n${text}`)
    total += text.length
  }
  await task.destroy()
  return pages.join('\n\n')
}

async function shrinkImage(f: File): Promise<string> {
  const bitmap = await createImageBitmap(f)
  const scale = Math.min(1, IMAGE_SIDE / Math.max(bitmap.width, bitmap.height))
  const canvas = document.createElement('canvas')
  canvas.width = Math.round(bitmap.width * scale)
  canvas.height = Math.round(bitmap.height * scale)
  const ctx = canvas.getContext('2d')!
  // Fond blanc : les zones transparentes d'un PNG ne deviennent pas noires en JPEG.
  ctx.fillStyle = '#fff'
  ctx.fillRect(0, 0, canvas.width, canvas.height)
  ctx.drawImage(bitmap, 0, 0, canvas.width, canvas.height)
  bitmap.close()
  return canvas.toDataURL('image/jpeg', 0.85)
}

/** Lit un fichier joint. Lève une erreur lisible si le format n'est pas pris en charge. */
export async function readAttachment(f: File): Promise<Attachment> {
  if (f.size > MAX_FILE_BYTES) throw new Error(`${f.name}: too large (25 MB at most).`)
  if (f.type.startsWith('image/')) {
    return { name: f.name, kind: 'image', dataUrl: await shrinkImage(f), size: f.size }
  }
  if (f.type === 'application/pdf' || /\.pdf$/i.test(f.name)) {
    const raw = await pdfText(f)
    if (raw.replace(/--- Page \d+ ---/g, '').trim().length < 20) {
      throw new Error(`${f.name}: no text found (a scanned PDF?). Send the pages as images instead.`)
    }
    return { name: f.name, kind: 'text', size: f.size, ...clip(raw) }
  }
  if (isText(f)) {
    return { name: f.name, kind: 'text', size: f.size, ...clip(await f.text()) }
  }
  throw new Error(`${f.name}: this format can't be read yet. Send text, code, PDF or an image.`)
}

/** Contenu envoyé au modèle pour un message : le texte des fichiers est placé avant la
 *  question, et les images suivent sous la forme attendue par les modèles qui voient. */
export function messageContent(text: string, attachments: Attachment[] | undefined, withImages: boolean): unknown {
  const files = (attachments ?? []).filter((a) => a.kind === 'text')
  const images = withImages ? (attachments ?? []).filter((a) => a.kind === 'image' && a.dataUrl) : []
  const body = [
    ...files.map(
      (a) => `<file name="${a.name.replace(/"/g, "'")}"${a.truncated ? ' truncated="true"' : ''}>\n${a.text}\n</file>`,
    ),
    text,
  ].join('\n\n')
  if (images.length === 0) return body
  return [{ type: 'text', text: body }, ...images.map((a) => ({ type: 'image_url', image_url: { url: a.dataUrl } }))]
}

export function sizeLabel(n: number) {
  if (n < 1024) return `${n} B`
  if (n < 1024 * 1024) return `${Math.round(n / 1024)} KB`
  return `${(n / 1024 / 1024).toFixed(1)} MB`
}
