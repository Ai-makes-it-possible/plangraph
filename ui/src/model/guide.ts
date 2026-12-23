/** A task's text read as a guide: its numbered steps, its commands, how long it takes and how one sees that it worked. */
export type Piece = { text: string } | { command: string }
export type Block = { pieces: Piece[] } | { steps: Piece[][]; start: number }

export interface Guide {
  blocks: Block[]
  /** How many numbered steps it has; 0 is no guide. */
  steps: number
  takes: string | null
  /** How one sees that the whole task worked; said here and no longer in the blocks. */
  worked: string[]
}

type Line = { step: number; text: string } | { command: string } | { text: string } | null

const STEP = /^\s{0,3}(\d{1,2})[.)]\s+(\S.*)$/
const FENCE = /^\s*```/
const DOLLAR = /^\s*\$\s+(\S.*)$/
/** A line after which the next ones are typed as they stand. */
const ASKS_TO_PASTE = /\b(?:paste|type|enter|run)\b.*:\s*$/i
const PROGRAMS = new Set(
  "apt brew cargo cat cd chmod chown cp curl docker dotnet fleet-msg gh git journalctl kubectl ls make mkdir mount mv net npm npx og-memory omnigraph pip pip3 plangraph podman python python3 rm rsync sc scp ssh sudo systemctl tailscale tar uv wget winget wsl".split(" "),
)
const TAKES = /\b(?:it takes|this takes|takes|together)\s+((?:(?:about|around|roughly|under|up to|less than)\s+)?\d+(?:\s*(?:to|-|–)\s*\d+)?\s*(?:seconds?|minutes?|min|hours?))\b/i
const WORKED = /\bit worked (?:when|if)\b/i
/** Between two sentences or paragraphs; kept, so that the text can be joined again. */
const BETWEEN = /(\n\s*\n|(?<=[.!?])\s+(?=["'(]?[A-Z0-9]))/
/** A whole sentence: one that a command does not cut in two and that introduces nothing. */
const SENTENCE = /^["'(]?[A-Z].*[.!?]["')]?$/

/** A program with something after it, a PowerShell verb, or a word with an option. */
function isCommand(span: string) {
  const [first = "", ...rest] = span.trim().split(/\s+/)
  if (!rest.length) return false
  return PROGRAMS.has(first) || /^[A-Z][a-z]+-[A-Z]\w+$/.test(first) || first.startsWith("./") || (/^[a-z][\w.-]*$/.test(first) && rest.some((word) => /^--?[a-z]/.test(word)))
}

function read(text: string): Line[] {
  const found: Line[] = []
  let fenced = false
  let continued: string[] = []
  /** Lines are to be typed: asked for, and whether one has come. */
  let asked: { given: boolean } | null = null
  for (const line of text.split(/\r?\n/)) {
    if (FENCE.test(line)) {
      fenced = !fenced
    } else if (fenced) {
      if (!continued.length && (!line.trim() || line.trim().startsWith("#"))) continue
      continued.push(continued.length ? line.trimEnd() : line.trim())
      if (line.trimEnd().endsWith("\\")) continue
      found.push({ command: continued.join("\n") })
      continued = []
    } else if (!line.trim()) {
      if (asked?.given) asked = null
      found.push(null)
    } else {
      const step = STEP.exec(line)
      const dollar = DOLLAR.exec(line)
      if (dollar) found.push({ command: dollar[1]!.trimEnd() })
      else if (!step && asked && !/[.?!]$/.test(line.trim())) {
        asked.given = true
        found.push({ command: line.trim() })
        continue
      } else found.push(step ? { step: Number(step[1]), text: step[2]!.trimEnd() } : { text: line.trimEnd() })
      asked = ASKS_TO_PASTE.test(line) ? { given: false } : null
    }
  }
  if (continued.length) found.push({ command: continued.join("\n") })
  return found
}

/** The text with each command between backticks taken out of it. */
function pieces(text: string): Piece[] {
  const found: Piece[] = []
  let plain = ""
  const flush = () => {
    const joined = plain.replace(/^\s*\n|\s+$/g, "")
    if (joined) found.push({ text: joined })
    plain = ""
  }
  text.split(/`([^`\n]+)`/).forEach((part, i) => {
    if (i % 2 === 0) plain += part
    else if (!isCommand(part)) plain += `\`${part}\``
    else {
      flush()
      found.push({ command: part.trim() })
    }
  })
  flush()
  return found
}

/**
 * The pieces without what the box above the text says: the sentences about how one sees that it worked, which go
 * to `into`, and a sentence that is nothing but the time.
 */
function lift(found: Piece[], into: string[], takes: string | null): Piece[] {
  return found.flatMap((piece): Piece[] => {
    if (!("text" in piece)) return [piece]
    const parts = piece.text.split(BETWEEN)
    let left = ""
    for (let i = 0; i < parts.length; i += 2) {
      const sentence = parts[i]!.replace(/\s+/g, " ").trim()
      if (takes && (sentence === `It takes ${takes}.` || sentence === `This takes ${takes}.`)) continue
      if (WORKED.test(sentence) && SENTENCE.test(sentence)) into.push(sentence)
      else left += parts[i]! + (parts[i + 1] ?? "")
    }
    const text = left.trim()
    return text ? [{ text }] : []
  })
}

/** Text that is still growing, and commands, in their order. */
type Draft = (string | { command: string })[]

const add = (into: Draft, text: string, joint: string) => {
  const last = into.at(-1)
  if (typeof last === "string") into[into.length - 1] = `${last}${joint}${text}`
  else into.push(text)
}
const done = (draft: Draft): Piece[] => draft.flatMap((part) => (typeof part === "string" ? pieces(part) : [part]))

export function readGuide(text: string): Guide {
  const blocks: ({ paragraph: Draft } | { steps: Draft[]; start: number })[] = []
  let blank = false
  for (const line of read(text)) {
    let last = blocks.at(-1)
    if (line === null) {
      blank = true
      if (last && "paragraph" in last) add(last.paragraph, "", "\n")
      continue
    }
    const list = last && "steps" in last ? last : null
    if ("step" in line) {
      if (list && line.step === list.start + list.steps.length) list.steps.push([line.text])
      else blocks.push({ steps: [[line.text]], start: line.step })
    } else if (list && "command" in line) {
      list.steps.at(-1)!.push(line)
    } else if (list && !blank && "text" in line && /^\s/.test(line.text)) {
      add(list.steps.at(-1)!, line.text.trim(), "\n")
    } else {
      if (!last || !("paragraph" in last)) blocks.push((last = { paragraph: [] }))
      if ("command" in line) last.paragraph.push(line)
      else add(last.paragraph, line.text, "\n")
    }
    blank = false
  }
  const guide = blocks.map((block): Block => ("steps" in block ? { start: block.start, steps: block.steps.map(done) } : { pieces: done(block.paragraph) }))
  // With several lists, a sentence outside them may be about one part only, so it stays where it stands.
  const oneTask = guide.filter((block) => "steps" in block).length <= 1
  const outside = guide.flatMap((block) => ("steps" in block ? [] : block.pieces.flatMap((piece) => ("text" in piece ? piece.text : []))))
  const takes = outside.map((each) => TAKES.exec(each)?.[1]).find(Boolean) ?? null
  const worked: string[] = []
  const left = guide.flatMap((block): Block[] => {
    if ("steps" in block || !oneTask) return [block]
    const pieces = lift(block.pieces, worked, takes)
    return pieces.length ? [{ pieces }] : []
  })
  return {
    blocks: left,
    steps: guide.reduce((sum, block) => sum + ("steps" in block ? block.steps.length : 0), 0),
    takes,
    worked,
  }
}
