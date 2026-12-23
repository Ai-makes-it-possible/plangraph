import { isDay } from "@/data/plan"

/** Whether the question was read from the running system, and when. */
export type Live = { read: false } | { read: true; at: string; source: string }

/** The lines of a description under "Decision parts:". */
export interface DecisionParts {
  /** The description without the lines of the block. */
  body: string
  refs: string[]
  /** The option that is recommended, by its id as written. */
  recommended: string | null
  /** What happens or waits without an answer, where there is no default. */
  noDefault: string | null
  /** Several answers may be chosen. */
  several: boolean
  live: Live | null
}

const HEADING = "Decision parts:"
const RFC3339 = /^(\d{4}-\d\d-\d\d)[Tt]([01]\d|2[0-3]):[0-5]\d:[0-5]\d(\.\d+)?([Zz]|[+-]\d\d:\d\d)$/

function readLive(line: string): Live | null {
  if (line === "Live: no") return { read: false }
  const [, at = "", source = ""] = /^Live: read (\S+)\s+(\S.*)$/.exec(line) ?? []
  const day = RFC3339.exec(at)?.[1]
  return day && isDay(day) && !Number.isNaN(Date.parse(at)) ? { read: true, at, source } : null
}

/** A doubled, unknown or broken line counts as missing. */
export function decisionParts(description: string): DecisionParts {
  const lines = description.split(/\r?\n/)
  const trimmed = lines.map((line) => line.trim())
  const headings = trimmed.flatMap((line, at) => (line === HEADING ? [at] : []))
  /** A block runs from its heading to the first blank line, which it takes along. */
  const taken = new Set<number>()
  for (const heading of headings) {
    for (let at = heading; at < lines.length; at++) {
      taken.add(at)
      if (!trimmed[at]) break
    }
  }
  // With a second heading no line counts.
  const block = headings.length === 1 ? trimmed.filter((line, at) => line && at > headings[0]! && taken.has(at)) : []
  /** The one line that starts so; null when there is none or more than one. */
  const only = (start: string) => {
    const found = block.filter((line) => line.startsWith(start))
    return found.length === 1 ? found[0]! : null
  }
  const live = only("Live:")
  return {
    body: lines.filter((_, at) => !taken.has(at)).join("\n").trim(),
    refs: [...new Set(block.flatMap((line) => /^Ref:\s*(\S.*)$/.exec(line)?.[1] ?? []))],
    recommended: /^Recommended:\s*(\S.*)$/.exec(only("Recommended:") ?? "")?.[1] ?? null,
    noDefault: /^No default:\s*(\S.*)$/.exec(only("No default:") ?? "")?.[1] ?? null,
    several: only("Several answers:") === "Several answers: yes",
    live: live === null ? null : readLive(live),
  }
}
