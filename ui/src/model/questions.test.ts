import { describe, expect, test } from "vitest"
import type { Answer } from "@/data/owner"
import { readPlan } from "@/data/plan"
import { answerable, questionsOf, sections, unanswered } from "./questions"

const NOW = Date.parse("2030-01-10T12:00:00Z")
const options = [
  { id: "a", label: "Blue", consequence: "It reads well at dusk." },
  { id: "b", label: "Green", consequence: "It matches the sheds." },
]
const choices = { options, default: "a", deadline: null, blocks: "the signs" }
const parts = (...lines: string[]) => `Which one?\n\nDecision parts:\n${lines.join("\n")}`
const ready = { kind: "question", waits_on_operator: true, choices, description: parts("Ref: decision:D-1", "Live: no") }

const item = (id: string, state: string, extra: Record<string, unknown> = {}, deps: string[] = [], project = "alpha") => ({
  project,
  id,
  key: `${project}:${id}`,
  title: id,
  state,
  depends_on: deps.map((d) => `alpha:${d}`),
  created_at: "2030-01-05T10:00:00Z",
  ...extra,
})

const read = (items: object[]) => readPlan({ items }).items
const list = (items: object[]) => questionsOf(read(items), NOW)
const keys = (items: object[]) => list(items).map((q) => q.item.id)

describe("T1: the questions", () => {
  test("waiting items that are not done, not cancelled and no decision", () => {
    const listed = keys([
      item("Q", "open", ready),
      item("LANE", "claimed", { waits_on_operator: true }),
      item("TASK", "in_review", { waits_on_operator: true, kind: "operator_task" }),
      item("DONE", "done", ready),
      item("DROPPED", "cancelled", ready),
      item("RECORD", "open", { waits_on_operator: true, kind: "decision" }),
      item("OTHER", "open"),
    ])
    expect(listed.sort()).toEqual(["LANE", "Q", "TASK"])
  })

  test("blocked items count once, through gates and goals and around a circle, never past a closed one", () => {
    const [q] = list([
      item("Q", "open", ready, ["C"]),
      item("A", "open", { priority: 2 }, ["Q"]),
      item("GATE", "open", { kind: "gate" }, ["Q"]),
      item("GOAL", "open", { kind: "goal" }, ["GATE"]),
      item("B", "claimed", { priority: 9 }, ["GOAL"]),
      item("C", "open", { priority: 2 }, ["B"]),
      item("OFF", "cancelled", {}, ["Q"]),
      item("BEHIND-OFF", "open", {}, ["OFF"]),
      item("DONE", "done", {}, ["Q"]),
      item("BEHIND-DONE", "open", {}, ["DONE"]),
    ])
    expect(q!.blocked.map((i) => i.id)).toEqual(["B", "A", "C"])
  })

  test("most blocking first, then their highest priority, then the older, then the key", () => {
    const order = keys([
      item("LATE", "open", { ...ready, created_at: "2030-01-09T10:00:00Z" }),
      item("B-SAME", "open", ready),
      item("A-SAME", "open", ready),
      item("OLD", "open", { ...ready, created_at: "2030-01-01T10:00:00Z" }),
      item("TWO", "open", ready),
      item("LOW", "open", ready),
      item("HIGH", "open", ready),
      item("x1", "open", {}, ["TWO"]),
      item("x2", "open", {}, ["TWO"]),
      item("x3", "open", { priority: 1 }, ["LOW"]),
      item("x4", "open", { priority: 7 }, ["HIGH"]),
    ])
    expect(order).toEqual(["TWO", "HIGH", "LOW", "OLD", "A-SAME", "B-SAME", "LATE"])
  })

  test("answered ones leave the open part, and only ready ones wait", () => {
    const all = list([item("Q", "open", ready), item("R", "open", ready), item("BARE", "open", { waits_on_operator: true }), item("B2", "open", { waits_on_operator: true })])
    const answer = {} as Answer
    const found = sections(all, new Map([["alpha:R", answer], ["alpha:B2", answer]]))
    const ids = (list: typeof all) => list.map((q) => q.item.id)
    expect([ids(found.waiting), ids(found.answered).sort(), ids(found.notReady)]).toEqual([["Q"], ["B2", "R"], ["BARE"]])
  })

  test("only open, claimed and in review items that wait for the owner can be answered", () => {
    const states = ["open", "claimed", "in_review", "done", "cancelled"]
    const found = read(states.map((state) => item(state, state, ready)))
    expect(found.filter(answerable).map((i) => i.id)).toEqual(["open", "claimed", "in_review"])
    expect(answerable({ ...found[0]!, state: "later" as never })).toBe(false)
    expect(answerable({ ...found[0]!, waitsOnOperator: false })).toBe(false)
  })

  test("broken choices count as none, a broken part of them as absent", () => {
    const of = (choices: unknown) => read([item("Q", "open", { choices, wait: "answer" })])[0]!
    for (const broken of ["text", 3, { options: "a" }, { options: [{ id: "a" }] }, { options: [{ id: "A B", label: "x" }] }, { options: [options[0], options[0]] }, { options: [{ id: "a", label: "x", consequence: 4 }] }]) {
      expect(of(broken).choices).toBeNull()
    }
    expect(of({ options, default: "z", deadline: "2030-02-30", blocks: " " }).choices).toEqual({ options, default: null, deadline: null, blocks: null, refs: null, multiple: null })
    expect(of(choices).wait).toBe("answer")
    expect(read([item("Q", "open", { wait: "later" })])[0]!.wait).toBeNull()
  })
})

describe("what a question lacks to be ready", () => {
  const missing = (extra: Record<string, unknown>) => list([item("Q", "open", { ...ready, ...extra })])[0]!.missing

  test("nothing when all parts are there", () => {
    expect(missing({})).toEqual([])
    expect(missing({ choices: { ...choices, default: null }, description: parts("No default: both work.", "Ref: decision:D-1", "Live: read 2030-01-10T09:00:00Z the harbour log") })).toEqual([])
  })

  test("each missing part in plain words", () => {
    expect(missing({ choices: null, description: "" })).toEqual([
      "no options",
      "no recommendation",
      "does not say what it blocks",
      "no reference",
      "does not say whether it was checked",
    ])
    expect(missing({ choices: { ...choices, options: [options[0]] } })).toEqual(["no options"])
    const five = ["a", "b", "c", "d", "e"].map((id) => ({ id, label: id, consequence: id }))
    expect(missing({ choices: { ...choices, options: five } })).toEqual(["more than 4 options"])
    expect(missing({ choices: { ...choices, options: [options[0], { id: "b", label: "Green" }] } })).toEqual(["an option does not say what it leads to"])
  })

  test("a reading older than 24 hours is not checked; a time ahead of now says nothing", () => {
    const live = (at: string) => missing({ description: parts("Ref: D-1", `Live: read ${at} the log`) })
    expect(live("2030-01-09T12:00:01Z")).toEqual([])
    expect(live("2030-01-09T11:59:00Z")).toEqual(["not checked since 2030-01-09 11:59 UTC"])
    expect(live("2030-01-09T12:00:00+02:00")).toEqual(["not checked since 2030-01-09 10:00 UTC"])
    expect(live("2030-01-11T12:00:00Z")).toEqual(["does not say whether it was checked"])
  })

  test("a reference is one of the forms, from the choices, the lines or the text", () => {
    const refs = (extra: Record<string, unknown>) => list([item("Q", "open", { ...ready, ...extra }), item("OTHER", "open")])[0]!.refs.map((r) => `${r.kind} ${r.text}`)
    expect(refs({ choices: { ...choices, refs: ["D-2"] } })).toEqual(["decision D-2"])
    expect(refs({})).toEqual(["decision decision:D-1"])
    expect(refs({ description: "See alpha:OTHER, not alpha:Q or alpha:GONE, D-7, #4 and pr:sheds#9." })).toEqual([
      "item alpha:OTHER",
      "decision D-7",
      "pr #4",
      "pr pr:sheds#9",
    ])
    expect(refs({ description: "As in item:OTHER and item:beta:B-1." })).toEqual(["item item:OTHER", "item item:beta:B-1"])
    expect(missing({ description: parts("Ref: https://elsewhere.invalid/x", "Live: no") })).toEqual(["no reference"])
    expect(missing({ choices: { ...choices, refs: [] } })).toEqual(["no reference"])
  })

  test("several answers come from the choices first, then from the line", () => {
    const multiple = (extra: Record<string, unknown>) => list([item("Q", "open", { ...ready, ...extra })])[0]!.multiple
    expect(multiple({})).toBe(false)
    expect(multiple({ description: parts("Several answers: yes") })).toBe(true)
    expect(multiple({ choices: { ...choices, multiple: false }, description: parts("Several answers: yes") })).toBe(false)
    expect(multiple({ choices: { ...choices, multiple: true } })).toBe(true)
    // Any other value of the field is not a yes, and the line does not stand in for it.
    expect(multiple({ choices: { ...choices, multiple: "yes" }, description: parts("Several answers: yes") })).toBe(false)
    expect(multiple({ choices: { ...choices, multiple: null }, description: parts("Several answers: yes") })).toBe(true)
  })
})

describe("what happens without an answer", () => {
  const says = (over: Record<string, unknown>, lines: string[] = [], readAt: number | null = NOW) =>
    unanswered(list([item("Q", "open", { ...ready, choices: { ...choices, ...over }, description: parts(...lines) })])[0]!, readAt)

  test("the default, with the day until which an answer counts", () => {
    expect(says({ deadline: "2030-01-10" })).toEqual({ sentence: "Without your answer by 2030-01-10: Blue.", short: "If you do not answer by 2030-01-10: Blue" })
    expect(says({})).toEqual({ sentence: "Without your answer: Blue.", short: "If you do not answer: Blue" })
  })

  test("after the day it says what was taken, but only after a read of the answers made after it", () => {
    expect(says({ deadline: "2030-01-09" })).toEqual({
      sentence: "No answer came by 2030-01-09, so this was taken: Blue. You can still change it.",
      short: "Taken after 2030-01-09: Blue",
    })
    // Clocks differ, so a read counts from two minutes past the end of the day.
    for (const readAt of [null, "2030-01-09T23:59:00Z", "2030-01-10T00:00:40Z", "2030-01-10T00:01:59Z"]) {
      expect(says({ deadline: "2030-01-09" }, [], readAt === null ? null : Date.parse(readAt))?.sentence, String(readAt)).toBe("Without your answer by 2030-01-09: Blue.")
    }
    expect(says({ deadline: "2030-01-09" }, [], Date.parse("2030-01-10T00:02:00Z"))?.short).toBe("Taken after 2030-01-09: Blue")
  })

  test("the reason for no default, and nothing where there is neither", () => {
    const waits = { sentence: "Without your answer this waits: both work.", short: "If you do not answer: it waits" }
    expect(says({ default: null }, ["No default: both work."])).toEqual(waits)
    // A default that is no option counts as missing.
    expect(says({ default: "z", deadline: "2030-01-09" }, ["No default: both work."])).toEqual(waits)
    expect(says({ default: "z" })).toBeNull()
    expect(says({ default: null, deadline: "2030-01-09" })).toBeNull()
  })
})
