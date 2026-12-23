/** A piece of a text: as written, or its numbered steps. */
export type TextPart = { text: string } | { steps: string[]; start: number }

const STEP = /^(0|[1-9]\d{0,5})\.\s+(\S.*)$/

/** The lines from `from` that number on by one, the number of the first, and the line after them. */
function stepsAt(lines: string[], from: number): { steps: string[]; start: number; end: number } {
  const steps: string[] = []
  let start = 0
  let end = from
  for (let at = from; at < lines.length; at++) {
    const line = lines[at]!
    if (!line.trim()) continue
    const step = STEP.exec(line)
    if (step && (!steps.length || Number(step[1]) === start + steps.length)) {
      if (!steps.length) start = Number(step[1])
      steps.push(step[2]!.trim())
    }
    // An indented line that follows its step directly belongs to it.
    else if (end === at && steps.length && /^\s/.test(line)) steps[steps.length - 1] += ` ${line.trim()}`
    else break
    end = at + 1
  }
  return { steps, start, end }
}

export function textParts(text: string): TextPart[] {
  const lines = text.split("\n")
  const parts: TextPart[] = []
  let plain: string[] = []
  const flush = () => {
    const joined = plain.join("\n").replace(/^\s*\n|\s+$/g, "")
    if (joined) parts.push({ text: joined })
    plain = []
  }
  for (let at = 0; at < lines.length; ) {
    const run = stepsAt(lines, at)
    if (run.steps.length >= 2) {
      flush()
      parts.push({ steps: run.steps, start: run.start })
      at = run.end
    } else plain.push(lines[at++]!)
  }
  flush()
  return parts
}
