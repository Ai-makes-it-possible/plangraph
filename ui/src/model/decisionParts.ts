import { isDay } from "@/data/plan"

/** Whether the question was read from the running system, and when. */
export type Live = { read: false } | { read: true; at: string; source: string }

/** The lines at the end of a description under "Decision parts:". */
export interface DecisionParts {
  /** The description without the block. */
  body: string
  refs: string[]
  /** Why there is no default. */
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
  const at = lines.map((line) => line.trim()).lastIndexOf(HEADING)
  const block = at < 0 ? [] : lines.slice(at + 1).map((line) => line.trim())
  /** The one line that starts so; null when there is none or more than one. */
  const only = (start: string) => {
    const found = block.filter((line) => line.startsWith(start))
    return found.length === 1 ? found[0]! : null
  }
  const live = only("Live:")
  return {
    body: (at < 0 ? description : lines.slice(0, at).join("\n")).trim(),
    refs: [...new Set(block.flatMap((line) => /^Ref:\s*(\S.*)$/.exec(line)?.[1] ?? []))],
    noDefault: /^No default:\s*(\S.*)$/.exec(only("No default:") ?? "")?.[1] ?? null,
    several: only("Several answers:") === "Several answers: yes",
    live: live === null ? null : readLive(live),
  }
}
