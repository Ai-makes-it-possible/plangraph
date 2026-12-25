import { describe, expect, test } from "vitest"
import type { Answer } from "@/data/owner"
import { readGroups } from "@/data/groups"
import { readPlan } from "@/data/plan"
import { cut } from "@/lib/format"
import { projectOrder } from "./order"
import { answerable, checked, marks, questionsOf, sections, unanswered } from "./questions"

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
const list = (items: object[]) => questionsOf(read(items), NOW, [])
const keys = (items: object[]) => list(items).map((q) => q.item.id)

describe("T1: the questions", () => {
  test("waiting items that are not done, not cancelled and no decision", () => {
    const found = sections(list([
      item("Q", "open", ready),
      item("LANE", "claimed", { waits_on_operator: true, choices }),
      item("TASK", "in_review", { waits_on_operator: true, choices, kind: "operator_task", description: "1. Turn the key." }),
      item("BARE", "open", { waits_on_operator: true }),
      item("DONE", "done", ready),
      item("DROPPED", "cancelled", ready),
      item("RECORD", "open", { waits_on_operator: true, kind: "decision" }),
      item("OTHER", "open"),
    ]), undefined)
    expect(found.waiting.map((q) => q.item.id).sort()).toEqual(["LANE", "Q", "TASK"])
    expect(found.later.map((q) => q.item.id).sort()).toEqual(["BARE", "RECORD"])
  })

  test("a reminder puts any open item off until its day, whichever part it stands in", () => {
    const all = list([
      item("Q", "open", ready),
      item("BARE", "open", { waits_on_operator: true }),
      item("TASK", "open", { waits_on_operator: true, kind: "operator_task" }),
      item("STAYS", "open", { waits_on_operator: true }),
    ])
    const days = new Map([["alpha:Q", "2030-02-03"], ["alpha:BARE", "2030-02-01"], ["alpha:TASK", "2030-02-02"]])
    const found = sections(all, undefined, days)
    const ids = (questions: ReturnType<typeof list>) => questions.map((q) => q.item.id)
    expect(ids(found.reminded)).toEqual(["BARE", "TASK", "Q"])
    expect([ids(found.waiting), ids(found.unguided), ids(found.later)]).toEqual([[], [], ["STAYS"]])
    // On its day each is back where it stood.
    const back = sections(all, undefined, new Map())
    expect([ids(back.waiting), ids(back.unguided), ids(back.later).sort()]).toEqual([["Q"], ["TASK"], ["BARE", "STAYS"]])
  })

  test("a task without steps that waits for nothing stands apart from what waits", () => {
    const task = { waits_on_operator: true, kind: "operator_task" }
    const found = sections(list([
      item("GUIDED", "open", { ...task, description: "1. Turn the key." }),
      item("BARE", "open", task),
      item("PICK", "claimed", { ...task, choices, description: "Turn the key." }),
      item("HELD", "open", task, ["OTHER"]),
      item("SAID", "open", task),
      item("Q", "open", ready),
      item("OTHER", "open"),
    ]), new Map([["alpha:SAID", {} as Answer]]))
    const ids = (questions: ReturnType<typeof list>) => questions.map((q) => q.item.id).sort()
    expect([ids(found.waiting), ids(found.unguided), ids(found.later), ids(found.answered)]).toEqual([["GUIDED", "Q"], ["BARE", "PICK"], ["HELD"], ["SAID"]])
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
    expect([ids(found.waiting), ids(found.answered).sort(), ids(found.later)]).toEqual([["Q"], ["B2", "R"], ["BARE"]])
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

describe("a rule is in force", () => {
  const rule = (state: string, deps: string[] = []) => item("RULE-1", state, { waits_on_operator: true, kind: "decision" }, deps)

  test("it is neither counted nor followed in what a question blocks", () => {
    const [q] = list([item("Q", "open", ready), rule("open", ["Q"]), item("BEHIND", "open", {}, ["RULE-1"]), item("A", "open", {}, ["Q"])])
    expect(q!.blocked.map((i) => i.id)).toEqual(["A"])
  })

  test("it is no reason to wait", () => {
    const later = (deps: string[]) =>
      list([item("Q", "open", { waits_on_operator: true }, deps), rule("open"), item("PAINT", "open")]).find((q) => q.item.id === "Q")!.later
    expect(later(["RULE-1"])).toBe("Not asked yet")
    expect(later(["RULE-1", "PAINT"])).toBe("Waits for PAINT")
  })

  test("a decision record that is no rule is waited for like any item", () => {
    const [q] = list([item("Q", "open", ready), item("D-REC", "open", { kind: "decision" }, ["Q"])])
    expect(q!.blocked.map((i) => i.id)).toEqual(["D-REC"])
  })
})

describe("what a question does not say", () => {
  const missing = (extra: Record<string, unknown>) => list([item("Q", "open", { ...ready, ...extra })])[0]!.unsaid

  test("nothing when all parts are there", () => {
    expect(missing({})).toEqual([])
    expect(missing({ choices: { ...choices, default: null }, description: parts("No default: both work.", "Ref: decision:D-1", "Live: read 2030-01-10T09:00:00Z the harbour log") })).toEqual([])
  })

  test("each missing part in plain words", () => {
    expect(missing({ choices: { options }, description: "" })).toEqual(["name a recommendation", "say what it holds up", "name a reference", "say whether it was checked"])
    expect(missing({ choices: { ...choices, options: [options[0], { id: "b", label: "Green" }] } })).toEqual(["say what each option leads to"])
    const five = ["a", "b", "c", "d", "e"].map((id) => ({ id, label: id, consequence: id }))
    expect(missing({ choices: { ...choices, options: five } })).toEqual([])
  })

  test("what is not asked has no such line", () => {
    expect(missing({ choices: null, description: "" })).toEqual([])
    expect(missing({ choices: { ...choices, options: [options[0]] }, description: "" })).toEqual([])
  })

  test("the age of a reading changes nothing; a missing or broken line counts as not said", () => {
    const live = (...lines: string[]) => missing({ description: parts("Ref: D-1", ...lines) })
    for (const at of ["2030-01-10T09:00:00Z", "2030-01-09T11:59:00Z", "2029-06-01T00:00:00Z"]) expect(live(`Live: read ${at} the log`)).toEqual([])
    expect(live("Live: no")).toEqual([])
    const unsaid = ["say whether it was checked"]
    expect(live()).toEqual(unsaid)
    for (const broken of ["Live: yes", "Live: read yesterday the log", "Live: read 2030-01-09T12:00:00Z", "Live: read 2030-01-11T12:00:00Z the log"]) {
      expect(live(broken), broken).toEqual(unsaid)
    }
    expect(live("Live: no", "Live: no")).toEqual(unsaid)
  })

  test("a time ahead of now says nothing", () => {
    // NOW is 2030-01-10T12:00:00Z.
    for (const at of ["2030-01-10T12:00:01Z", "2030-01-10T12:00:30Z", "2030-01-10T12:02:00Z", "2030-01-11T12:00:00Z"]) {
      const [ahead] = list([item("Q", "open", { ...ready, description: parts("Ref: D-1", `Live: read ${at} the log`) })])
      expect(checked(ahead!.parts.live, NOW), at).toBeNull()
      expect(ahead!.unsaid, at).toEqual(["say whether it was checked"])
    }
  })

  test("a recommendation is a line, a default or a reason for none; a line has to name an option", () => {
    const of = (byDefault: string | null, ...lines: string[]) => missing({ choices: { ...choices, default: byDefault }, description: parts("Ref: D-1", "Live: no", ...lines) })
    expect(of("a")).toEqual([])
    expect(of(null, "Recommended: b")).toEqual([])
    expect(of(null, "No default: both work.")).toEqual([])
    expect(of(null)).toEqual(["name a recommendation"])
    expect(of("a", "Recommended: z")).toEqual(["recommend one of its options"])
    expect(of(null, "Recommended: a b")).toEqual(["recommend one of its options"])
    // A doubled line counts as none.
    expect(of(null, "Recommended: a", "Recommended: b")).toEqual(["name a recommendation"])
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
    expect(missing({ description: parts("Ref: https://elsewhere.invalid/x", "Live: no") })).toEqual(["name a reference"])
    expect(missing({ choices: { ...choices, refs: [] } })).toEqual(["name a reference"])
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
    const waits = { sentence: "Without your answer: both work.", short: "If you do not answer: both work." }
    expect(says({ default: null }, ["No default: both work."])).toEqual(waits)
    // A default that is no option counts as missing.
    expect(says({ default: "z", deadline: "2030-01-09" }, ["No default: both work."])).toEqual(waits)
    expect(says({ default: "z" })).toBeNull()
    expect(says({ default: null, deadline: "2030-01-09" })).toBeNull()
    // The recommendation says nothing about what happens.
    expect(says({ default: null }, ["Recommended: a"])).toBeNull()
    // Neither does a passed day: nothing was taken.
    expect(says({ default: null, deadline: "2030-01-09" }, ["No default: on 2030-01-09 the old fence comes down."])?.short).toBe(
      "If you do not answer: on 2030-01-09 the old fence comes down.",
    )
  })

  test("a long text for no default is whole in the list and above the options", () => {
    const long = `on Friday ${"the old fence is taken down ".repeat(6)}for good`
    const found = says({ default: null }, [`No default: ${long}`])!
    expect(found.sentence).toBe(`Without your answer: ${long}`)
    expect(found.short).toBe(`If you do not answer: ${long}`)
  })
})

describe("the two marks of an option", () => {
  const both = ["recommended", "taken without an answer"]
  test.each([
    // [default, lines, marks of a, marks of b]
    [null, [], [], []],
    ["a", [], ["taken without an answer"], []],
    [null, ["Recommended: a"], ["recommended"], []],
    ["a", ["Recommended: a"], both, []],
    ["a", ["Recommended: b"], ["taken without an answer"], ["recommended"]],
    ["a", ["Recommended: z"], ["taken without an answer"], []],
    ["z", ["Recommended: b"], [], ["recommended"]],
    ["a", ["Recommended: a", "Recommended: b"], ["taken without an answer"], []],
    [null, ["Recommended:"], [], []],
  ])("default %s with %j", (byDefault, lines, first, second) => {
    const [q] = list([item("Q", "open", { ...ready, choices: { ...choices, default: byDefault }, description: parts(...lines) })])
    expect([marks(q!, "a"), marks(q!, "b")]).toEqual([first, second])
  })
})

describe("when the state was last checked", () => {
  const of = (line: string) => checked(list([item("Q", "open", { ...ready, description: parts(line) })])[0]!.parts.live, NOW)
  const read = (at: string) => of(`Live: read ${at} the harbour log`)

  test.each([
    ["2030-01-10T11:59:30Z", "Checked just now", false],
    ["2030-01-10T11:59:00Z", "Checked 1 minute ago", false],
    ["2030-01-10T11:00:00Z", "Checked 1 hour ago", false],
    ["2030-01-09T12:00:01Z", "Checked 23 hours ago", false],
    ["2030-01-09T12:00:00Z", "Checked 1 day ago", true],
    ["2030-01-08T12:00:00Z", "Checked 2 days ago", true],
  ])("%s is %s", (at, words, old) => {
    expect(read(at)).toEqual({ words: `${words}: the harbour log`, old })
  })

  test("not in the running system, and nothing for a line that cannot be read", () => {
    expect(of("Live: no")).toEqual({ words: "Not checked in the running system.", old: false })
    expect(of("Live: maybe")).toBeNull()
    expect(read("2030-01-11T12:00:00Z")).toBeNull()
  })
})

describe("a cut", () => {
  test("keeps the whole words within 100 characters", () => {
    const word = "harbour "
    expect(cut("short")).toBe("short")
    expect(cut("x".repeat(100))).toBe("x".repeat(100))
    // Twelve words are 95 characters; the thirteenth would pass 100.
    expect(cut(word.repeat(13).trim())).toBe(`${word.repeat(12).trim()}…`)
    expect(cut(`${"a".repeat(100)} tail`)).toBe(`${"a".repeat(100)}…`)
    expect(cut("x".repeat(130))).toBe(`${"x".repeat(100)}…`)
    // A character of two code units is never split.
    expect(cut("🌊".repeat(101))).toBe(`${"🌊".repeat(100)}…`)
  })
})

describe("the order of the list", () => {
  const due = (id: string, deadline: string | null, project: string) => item(id, "open", { ...ready, choices: { ...choices, deadline } }, [], project)
  const items = read([
    due("A-NONE", null, "alpha"),
    due("A-FAR", "2030-06-01", "alpha"),
    due("B-NONE", null, "beta"),
    due("B-TODAY", "2030-01-10", "beta"),
    due("D-NONE", null, "delta"),
    due("G-NONE", null, "gamma"),
    due("G-OVER", "2030-01-09", "gamma"),
    due("G-SAME", "2030-06-01", "gamma"),
    due("Q-NONE", null, "quiet"),
    item("x1", "open", { depends_on: ["gamma:G-OVER"] }, [], "gamma"),
  ])
  const groups = readGroups({
    schema: 1,
    groups: [],
    projects: [{ project: "gamma", order: 1 }, { project: "beta", order: 2 }, { project: "quiet", order: 3, hidden: true }],
  })
  const order = (names: string[], seq: number) => ({ order: names, login: "alex", at: "2030-01-02T10:00:00Z", seq })

  // NOW is 2030-01-10.
  test.each([
    // Deadlines that are not over, then gamma (the one that blocks first), beta, the hidden one, and the rest by open items.
    ["no saved order", null, ["B-TODAY", "G-SAME", "A-FAR", "G-OVER", "G-NONE", "B-NONE", "Q-NONE", "A-NONE", "D-NONE"]],
    ["only the start value", order(["delta", "alpha"], 0), ["B-TODAY", "G-SAME", "A-FAR", "G-OVER", "G-NONE", "B-NONE", "Q-NONE", "A-NONE", "D-NONE"]],
    // What it does not name, beta and quiet, follows by name.
    ["a saved order", order(["delta", "alpha", "gamma"], 4), ["B-TODAY", "A-FAR", "G-SAME", "D-NONE", "A-NONE", "G-OVER", "G-NONE", "B-NONE", "Q-NONE"]],
  ])("%s", (_, saved, expected) => {
    expect(questionsOf(items, NOW, projectOrder(items, groups, saved)).map((q) => q.item.id)).toEqual(expected)
  })
})

describe("what the owner has answered", () => {
  const items = [
    item("OPEN", "open", ready),
    item("OTHERS", "open"),
    item("DONE", "done", ready),
    item("DROPPED", "cancelled", ready),
    item("NEXT", "open", {}, ["DONE"]),
    item("SILENT", "done", ready),
  ]
  const answers = new Map(["OPEN", "OTHERS", "DONE", "DROPPED", "GONE"].map((id) => [`alpha:${id}`, {}]))

  test("is listed whoever it belongs to now and whether it is open, done or cancelled", () => {
    const found = sections(questionsOf(read(items), NOW, [], answers), answers)
    expect(found.answered.map((q) => q.item.id).sort()).toEqual(["DONE", "DROPPED", "OPEN", "OTHERS"])
    expect(found.gone).toEqual(["alpha:GONE"])
    expect([...found.waiting, ...found.later]).toEqual([])
  })

  test("is no rule, whatever is saved for it", () => {
    const rules = [item("RULE-1", "open", { kind: "decision" })]
    const saved = new Map([["alpha:RULE-1", {}]])
    const found = sections(questionsOf(read(rules), NOW, [], saved), saved)
    expect([found.answered, found.gone, found.waiting, found.unguided, found.later]).toEqual([[], [], [], [], []])
  })

  test("a done item is not said to block anything", () => {
    const done = questionsOf(read(items), NOW, [], answers).find((q) => q.item.id === "DONE")!
    expect(done.blocked).toEqual([])
  })
})
