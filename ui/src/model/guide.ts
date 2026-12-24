/** A task's text read as a guide: its numbered steps, its commands, how long it takes and how one sees that it worked. */
export type Piece = { text: string } | { command: string } | { output: string }
export type Block = { pieces: Piece[] } | { steps: Piece[][]; start: number }

export interface Guide {
  blocks: Block[]
  /** How many numbered steps it has; 0 is no guide. */
  steps: number
  /** How long the whole task takes, as said before the first list. */
  takes: string | null
  /** How one sees that the whole task worked; said here and no longer in the blocks. */
  worked: string[]
}

type Line = { step: number; text: string } | { command: string } | { output: string } | { text: string } | null

const STEP = /^\s{0,3}(\d{1,2})[.)]\s+(\S.*)$/
const FENCE = /^\s*```/
const DOLLAR = /^\s*\$\s+(\S.*)$/
/** A line after which the next ones are typed as they stand. */
const ASKS_TO_PASTE = /\b(?:paste|type|enter|run)\b.*:\s*$/i
const PROGRAMS = new Set(
  "apt brew cargo cat cd chmod chown cp curl docker dotnet echo fleet-msg gh git journalctl kubectl ls make mkdir mount mv net npm npx og-memory omnigraph pip pip3 plangraph podman python python3 rm rsync sc scp ssh sudo systemctl tailscale tar uv wget winget wsl".split(" "),
)
const TAKES = /\b(?:it takes|this takes|takes|together)\s+((?:(?:about|around|roughly|under|up to|less than)\s+)?\d+(?:\s*(?:to|-|–)\s*\d+)?\s*(?:seconds?|minutes?|min|hours?))\b/i
const WORKED = /\bit worked (?:when|if)\b/i
/** Between two sentences or paragraphs; kept, so that the text can be joined again. */
const BETWEEN = /(\n\s*\n|(?<=[.!?])\s+(?=["'(]?[A-Z0-9]))/
/** A whole sentence: one that a command does not cut in two and that introduces nothing. */
const SENTENCE = /^["'(]?[A-Z].*[.!?]["')]?$/

/** A program with something after it, a PowerShell verb, or a word with an option. */
export function isCommand(span: string) {
  const [first = "", ...rest] = span.trim().split(/\s+/)
  if (!rest.length) return false
  return PROGRAMS.has(first) || /^[A-Z][a-z]+-[A-Z]\w+$/.test(first) || first.startsWith("./") || (/^[a-z][\w.-]*$/.test(first) && rest.some((word) => /^--?[a-z]/.test(word)))
}

/** The command of the "$ " line at `from`, with the lines it continues on, and the number of the last of them. */
function dollarAt(lines: string[], from: number): { command: string; last: number } | null {
  const first = DOLLAR.exec(lines[from]!)
  if (!first) return null
  const command = [first[1]!.trimEnd()]
  let last = from
  // Backslashes in pairs are escaped ones; only an odd one left over continues the line.
  while (command.at(-1)!.match(/\\*$/)![0].length % 2 === 1 && last + 1 < lines.length) command.push(lines[++last]!.trimEnd())
  return { command: command.join("\n"), last }
}

/** A fenced block is one command as it stands; with "$ " lines, only those are commands and the others their output. */
function fenced(lines: string[]): Line[] {
  if (!lines.some((line) => DOLLAR.test(line))) return lines.some((line) => line.trim()) ? [{ command: lines.join("\n") }] : []
  const found: Line[] = []
  let output: string[] = []
  const flush = () => {
    const said = output.join("\n").trimEnd()
    if (said.trim()) found.push({ output: said })
    output = []
  }
  for (let at = 0; at < lines.length; at++) {
    const typed = dollarAt(lines, at)
    if (!typed) output.push(lines[at]!)
    else {
      flush()
      found.push({ command: typed.command })
      at = typed.last
    }
  }
  flush()
  return found
}

function read(text: string): Line[] {
  const lines = text.split(/\r?\n/)
  const found: Line[] = []
  let block: string[] | null = null
  /** The next line that is not empty is to be typed. */
  let asked = false
  for (let at = 0; at < lines.length; at++) {
    const line = lines[at]!
    if (FENCE.test(line)) {
      if (block) found.push(...fenced(block))
      block = block ? null : []
      asked = false
    } else if (block) {
      block.push(line)
    } else if (!line.trim()) {
      found.push(null)
    } else {
      const typed = dollarAt(lines, at)
      const step = STEP.exec(line)
      if (typed) {
        found.push({ command: typed.command })
        at = typed.last
        asked = false
      } else if (asked && !step) {
        found.push({ command: line.trim() })
        asked = false
      } else {
        found.push(step ? { step: Number(step[1]), text: step[2]!.trimEnd() } : { text: line.trimEnd() })
        asked = ASKS_TO_PASTE.test(line)
      }
    }
  }
  if (block) found.push(...fenced(block))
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

/** The pieces without the sentences that the box above the text says. */
function lift(found: Piece[], boxed: (sentence: string) => boolean): Piece[] {
  return found.flatMap((piece): Piece[] => {
    if (!("text" in piece)) return [piece]
    const parts = piece.text.split(BETWEEN)
    let left = ""
    for (let i = 0; i < parts.length; i += 2) {
      if (!boxed(parts[i]!.replace(/\s+/g, " ").trim())) left += parts[i]! + (parts[i + 1] ?? "")
    }
    const text = left.trim()
    return text ? [{ text }] : []
  })
}

/** Text that is still growing, and commands and their output, in their order. */
type Draft = (string | { command: string } | { output: string })[]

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
    } else if (list && ("command" in line || "output" in line)) {
      list.steps.at(-1)!.push(line)
    } else if (list && !blank && "text" in line && /^\s/.test(line.text)) {
      add(list.steps.at(-1)!, line.text.trim(), "\n")
    } else {
      if (!last || !("paragraph" in last)) blocks.push((last = { paragraph: [] }))
      if ("command" in line || "output" in line) last.paragraph.push(line)
      else add(last.paragraph, line.text, "\n")
    }
    blank = false
  }
  const guide = blocks.map((block): Block => ("steps" in block ? { start: block.start, steps: block.steps.map(done) } : { pieces: done(block.paragraph) }))
  const first = guide.findIndex((block) => "steps" in block)
  /** Before the first list a sentence is about the whole task. */
  const intro = (at: number) => first < 0 || at < first
  const before = guide.flatMap((block, at) => ("pieces" in block && intro(at) ? block.pieces.flatMap((piece) => ("text" in piece ? piece.text : [])) : []))
  const takes = before.map((each) => TAKES.exec(each)?.[1]).find(Boolean)?.replace(/\s+/g, " ") ?? null
  // With several lists, how it worked outside them may be about one part only, so it stays where it stands.
  const oneTask = guide.filter((block) => "steps" in block).length <= 1
  const worked: string[] = []
  const left = guide.flatMap((block, at): Block[] => {
    if ("steps" in block) return [block]
    const pieces = lift(block.pieces, (sentence) => {
      if (intro(at) && takes && (sentence === `It takes ${takes}.` || sentence === `This takes ${takes}.`)) return true
      if (!oneTask || !WORKED.test(sentence) || !SENTENCE.test(sentence)) return false
      worked.push(sentence)
      return true
    })
    return pieces.length ? [{ pieces }] : []
  })
  return {
    blocks: left,
    steps: guide.reduce((sum, block) => sum + ("steps" in block ? block.steps.length : 0), 0),
    takes,
    worked,
  }
}
