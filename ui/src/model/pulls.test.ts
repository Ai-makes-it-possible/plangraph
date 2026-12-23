import { describe, expect, test } from "vitest"
import { readPulls, WAITS_FOR } from "@/data/pulls"
import { groupPulls, reasonText } from "./pulls"

const pull = (number: number, waits_for: string, extra = {}) => ({ number, title: `change ${number}`, waits_for, ...extra })
const read = (...pull_requests: unknown[]) => readPulls({ schema: 1, pull_requests }).pullRequests

describe("pull requests", () => {
  test("the reason is the file's, in plain words with its detail", () => {
    const words = (waits: string, extra = {}) => reasonText(read(pull(1, waits, extra))[0]!)
    // The producer's detail of a queued one is its place again.
    expect(words("in_queue", { detail: "2", queue_position: 2 })).toBe("Waits in the queue at place 2")
    expect(words("in_queue")).toBe("Waits in the queue")
    expect(words("draft")).toBe("Draft")
    expect(words("conflict")).toBe("Conflict with main")
    expect(words("check_failed", { detail: "lint" })).toBe("A check failed: lint")
    expect(words("check_failed")).toBe("A check failed")
    expect(words("finding_open", { detail: "1" })).toBe("1 finding is open")
    expect(words("finding_open", { detail: "3" })).toBe("3 findings are open")
    expect(words("finding_open")).toBe("A finding is open")
    expect(words("review_missing")).toBe("A review is missing")
    expect(words("checks_running", { detail: "3 of 7" })).toBe("Checks are running (3 of 7)")
    expect(words("decision_missing")).toBe("Waits for a decision")
    expect(words("unknown", { detail: "check runs" })).toBe("Reason unknown: check runs")
    expect(words("something new")).toBe("Reason unknown")
  })

  test("grouped by reason, those that need a person first, the queue by place", () => {
    const groups = groupPulls(
      read(
        pull(1, "in_queue", { queue_position: 2 }),
        pull(2, "checks_running"),
        pull(3, "in_queue", { queue_position: 1 }),
        pull(4, "review_missing", { opened_at: "2030-01-03T00:00:00Z" }),
        pull(5, "decision_missing"),
        pull(6, "review_missing", { opened_at: "2030-01-01T00:00:00Z" }),
      ),
    )
    expect(groups.map((g) => [g.waitsFor, g.pulls.map((p) => p.number)])).toEqual([
      ["decision_missing", [5]],
      ["review_missing", [6, 4]],
      ["checks_running", [2]],
      ["in_queue", [3, 1]],
    ])
  })

  test("every reason has a group", () => {
    const all = groupPulls(read(...WAITS_FOR.map((w, i) => pull(i, w))))
    expect(all.map((g) => g.waitsFor).sort()).toEqual([...WAITS_FOR].sort())
  })
})
