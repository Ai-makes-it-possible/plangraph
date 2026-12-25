import { describe, expect, test } from "vitest"
import type { Answer } from "@/data/owner"
import { readPlan } from "@/data/plan"
import { historyOf, narrow, saysOnly } from "./history"

const NOW = Date.parse("2030-03-01T00:00:00Z")
const day = (n: number) => `2030-02-${String(n).padStart(2, "0")}T10:00:00Z`
const row = (id: string, state: string, extra: object = {}) => ({ project: "harbour", id, key: `harbour:${id}`, title: `The ${id.toLowerCase()}`, state, depends_on: [], updated_at: day(1), ...extra })
const owner = { operator: true }
const saved = (over: Partial<Answer> = {}): Answer => ({ options: ["blue"], labels: ["Blue"], text: "", login: "alex", at: day(20), seq: 4, to: "desk", delivery: "confirmed", itemChanged: false, ...over })

const items = () =>
  readPlan({
    items: [
      row("DONE", "done", { ...owner, kind: "operator_task", wait: "task", done_at: day(10) }),
      row("OFF", "cancelled", { ...owner, updated_at: day(12), note: "no longer needed" }),
      row("CHAT", "done", { kind: "question", done_at: day(8), answer: { text: "the green one", decision_id: "D-7" } }),
      row("TOLD", "open", { ...owner, waits_on_operator: false, answer: { text: "on Friday", decision_id: null }, updated_at: day(5) }),
      row("OPEN", "open", { ...owner, waits_on_operator: true }),
      row("ASKED", "open", { ...owner, waits_on_operator: true, answer: { text: "half of it" } }),
      row("LANE", "done", { done_at: day(9) }),
      row("RULE-1", "done", { ...owner, kind: "decision", done_at: day(9) }),
      row("SAID", "claimed", { ...owner, waits_on_operator: true }),
    ],
  }).items

const answers = new Map([
  ["harbour:SAID", saved({ text: "after the storm" })],
  ["harbour:GONE", saved({ at: day(2), labels: ["Red"] })],
])

describe("T1: the history of what was the owner's", () => {
  test("lists what was answered, done or cancelled, newest first", () => {
    const past = historyOf(items(), answers, new Map())
    expect(past.map((each) => [each.key.split(":")[1], each.when?.label, each.state])).toEqual([
      ["SAID", "Answered", "claimed"],
      ["OFF", "Last changed", "cancelled"],
      ["DONE", "Done", "done"],
      ["CHAT", "Done", "done"],
      ["TOLD", "Last changed", "open"],
      ["GONE", "Answered", null],
    ])
  })

  test("lists no rule, whatever else holds for it", () => {
    const rules = readPlan({
      items: [
        row("RULE-2", "open", { kind: "decision", answer: { text: "yes" } }),
        row("RULE-3", "done", { ...owner, kind: "decision", answer: { text: "no" } }),
        row("RULE-4", "open", { kind: "decision" }),
      ],
    }).items
    expect(historyOf(rules, new Map([["harbour:RULE-4", saved()]]), new Map([["harbour:RULE-2", 3]]))).toEqual([])
  })

  test("keeps the answer and the note as the plan holds them, and says of a task that it is one", () => {
    const past = new Map(historyOf(items(), answers, new Map()).map((each) => [each.key.split(":")[1], each]))
    expect([past.get("CHAT")!.answer, past.get("CHAT")!.decision, past.get("CHAT")!.note]).toEqual(["the green one", "D-7", null])
    expect([past.get("OFF")!.answer, past.get("OFF")!.note]).toEqual([null, "no longer needed"])
    expect([past.get("DONE")!.task, past.get("CHAT")!.task, past.get("DONE")!.answer]).toEqual([true, false, null])
    expect(past.get("SAID")!.saved!.text).toBe("after the storm")
  })

  test("lists an answer that cannot be read", () => {
    const past = historyOf(items(), new Map(), new Map([["harbour:OPEN", 9]]))
    expect(past.filter((each) => each.unreadable).map((each) => each.key)).toEqual(["harbour:OPEN"])
  })

  test.each([
    [{ query: "friday" }, ["TOLD"]],
    [{ query: "  Storm " }, ["SAID"]],
    [{ query: "red" }, ["GONE"]],
    [{ query: "no longer" }, ["OFF"]],
    [{ query: "harbour:chat" }, ["CHAT"]],
    [{ query: "the done" }, ["DONE"]],
    [{ days: 7 }, []],
    [{ days: 15 }, ["SAID"]],
    [{ days: 18 }, ["SAID", "OFF"]],
    [{ project: "orchard" }, []],
  ])("narrows by %o", (over, found) => {
    const past = historyOf(items(), answers, new Map())
    expect(narrow(past, { project: null, days: null, query: "", ...over }, NOW).map((each) => each.key.split(":")[1])).toEqual(found)
  })

  test("takes 600 entries", () => {
    const many = readPlan({ items: Array.from({ length: 600 }, (_, n) => row(`N-${n}`, "done", { ...owner, done_at: day(1 + (n % 28)) })) }).items
    const past = historyOf(many, new Map(), new Map())
    expect(past).toHaveLength(600)
    expect(narrow(past, { project: "harbour", days: null, query: "n-599" }, NOW)).toHaveLength(1)
  })
})

describe("T3: whether a text of the plan says only what was saved", () => {
  test("it does where it is the one chosen option id and no words were added", () => {
    expect(saysOnly(saved(), "blue")).toBe(true)
    expect(saysOnly(saved(), " blue\n")).toBe(true)
  })

  test("no words are compared", () => {
    for (const text of ["Blue", "blue.", "“blue”", "blue after all"]) expect(saysOnly(saved(), text)).toBe(false)
    expect(saysOnly(saved({ text: "the near one" }), "blue")).toBe(false)
    expect(saysOnly(saved({ options: ["blue", "green"] }), "blue")).toBe(false)
    expect(saysOnly(saved({ options: [], text: "blue" }), "blue")).toBe(false)
  })
})

describe("T4: what the service says of the past", () => {
  const recorded = new Map([
    ["harbour:CHAT", { answered: { at: day(9), by: "desk" } }],
    ["harbour:OFF", { cancelled: { at: day(3) } }],
    ["harbour:DONE", { answered: { at: day(2), by: "desk" }, cancelled: { at: day(2) } }],
  ])
  const past = new Map(historyOf(items(), new Map(), new Map(), recorded).map((each) => [each.key.split(":")[1], each]))

  test("gives the time of an answer and of a cancellation, and who recorded the answer", () => {
    expect([past.get("CHAT")!.when, past.get("CHAT")!.by]).toEqual([{ label: "Answered", at: day(9) }, "desk"])
    expect(past.get("OFF")!.when).toEqual({ label: "Cancelled", at: day(3) })
  })

  test("counts only for an item that still holds that end", () => {
    expect([past.get("DONE")!.when, past.get("DONE")!.by]).toEqual([{ label: "Done", at: day(10) }, null])
  })
})
