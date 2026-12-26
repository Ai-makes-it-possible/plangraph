import { describe, expect, test } from "vitest"
import type { Answer, Way } from "@/data/owner"
import { stamp, timedWayLine, wayLine } from "@/lib/format"

const AT = "2026-03-05T09:30:00Z"
/** When the named session took it, which is not when the line was sent. */
const TOOK = "2026-03-05T09:45:00Z"
const answer = (more: Partial<Answer> = {}): Answer => ({
  ...{ options: ["a"], labels: [], text: "", login: "owner", at: AT, seq: 7 },
  ...{ to: "demo-lead", delivery: "unconfirmed", itemChanged: false },
  ...more,
})
const way = (state: Way["state"], to: string | null = null, at: string | null = null): Way => ({ state, to, at })

describe("how far a saved answer got to the session that asked", () => {
  test("each of the four states has its words, in the list and on the item", () => {
    const said: [Way, string][] = [
      [way("saved"), "Saved"],
      [way("delivered", "writer", AT), `Delivered to writer at ${stamp(AT)}`],
      [way("taken", "writer", AT), `Taken at ${stamp(AT)}`],
      [way("overseer"), "Nobody has taken it yet, the overseer was told"],
    ]
    for (const [state, words] of said) {
      expect(wayLine(answer({ way: state }))).toBe(words)
      expect(timedWayLine(answer({ way: state, takenAt: null }))).toBe(words)
    }
  })

  test("a take by the named session stays said until the asker has taken the line", () => {
    const taken = { delivery: "confirmed" as const, takenAt: TOOK }
    expect(timedWayLine(answer({ ...taken, way: way("delivered", "writer", AT) }))).toBe(`Taken by demo-lead, ${stamp(TOOK)}`)
    expect(timedWayLine(answer({ ...taken, way: way("taken", "writer", AT) }))).toBe(`Taken at ${stamp(AT)}`)
  })

  test("without a state of the service the line is as before", () => {
    expect(wayLine(answer())).toBe("Not read by demo-lead yet")
    expect(wayLine(answer({ to: null }))).toBeNull()
  })
})
