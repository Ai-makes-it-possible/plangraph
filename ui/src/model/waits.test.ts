import { describe, expect, test } from "vitest"
import { readGroups } from "@/data/groups"
import { readPlan } from "@/data/plan"
import { buildTree } from "./tree"
import { projectRows } from "./projects"
import { questionsOf, sections } from "./questions"

const NOW = Date.parse("2030-01-10T12:00:00Z")
const groups = readGroups({ schema: 1, groups: [] })
const row = (id: string, state: string, extra: object = {}) => ({ project: "alpha", id, key: `alpha:${id}`, title: id, state, track: "A", depends_on: [] as string[], ...extra })
/** What the item under test may depend on; none of these is the owner's. */
const OTHERS = [row("DEP", "open", { title: "Paint the signs" }), row("DONE", "done"), row("OFF", "cancelled")]
const DEPENDS = { none: [], open: ["DEP"], done: ["DONE"], cancelled: ["OFF"], unknown: ["GONE"], both: ["DONE", "DEP"] }

const choices = (count: number) =>
  count ? { options: [1, 2].slice(0, count).map((n) => ({ id: `o${n}`, label: `Option ${n}`, consequence: "It follows." })) } : undefined

const NOT = "Not asked yet"
const DEP = "Waits for Paint the signs"

describe("T6: what waits for the owner", () => {
  test.each([
    // [kind, operator, options, state, id, depends on, red number, on the map, in Questions, in Yours later]
    ["question", true, 2, "open", "Q", "none", 1, 1, true, null],
    ["question", true, 2, "open", "Q", "open", 1, 1, true, null],
    ["question", true, 2, "claimed", "Q", "none", 1, 1, true, null],
    [null, true, 2, "claimed", "LANE", "none", 1, 1, true, null],
    ["operator_task", true, 2, "in_review", "T", "none", 1, 1, true, null],
    ["question", true, 2, "open", "RULE-1", "none", 1, 1, true, null],
    ["question", true, 1, "open", "Q", "none", 0, 0, false, NOT],
    ["question", true, 0, "open", "Q", "none", 0, 0, false, NOT],
    ["question", true, 0, "open", "Q", "open", 0, 0, false, DEP],
    ["question", true, 0, "open", "Q", "done", 0, 0, false, NOT],
    ["question", true, 0, "open", "Q", "cancelled", 0, 0, false, NOT],
    ["question", true, 0, "open", "Q", "unknown", 0, 0, false, NOT],
    ["question", true, 0, "open", "Q", "both", 0, 0, false, DEP],
    ["question", true, 1, "claimed", "Q", "open", 0, 0, false, DEP],
    // A task that nothing holds back can be done now, with or without options.
    ["operator_task", true, 0, "open", "T", "none", 1, 1, true, null],
    ["operator_task", true, 0, "claimed", "T", "done", 1, 1, true, null],
    ["operator_task", true, 1, "open", "T", "cancelled", 1, 1, true, null],
    ["operator_task", true, 0, "open", "T", "unknown", 1, 1, true, null],
    ["operator_task", true, 0, "open", "T", "open", 0, 0, false, DEP],
    ["operator_task", true, 0, "in_review", "T", "none", 0, 0, false, "In review"],
    ["operator_task", true, 0, "done", "T", "none", 0, 0, false, null],
    ["operator_task", false, 0, "open", "T", "none", 0, 0, false, null],
    [null, true, 0, "claimed", "LANE", "open", 0, 0, false, DEP],
    ["question", false, 2, "open", "Q", "none", 0, 0, false, null],
    ["question", false, 0, "open", "Q", "open", 0, 0, false, null],
    ["question", true, 2, "done", "Q", "none", 0, 0, false, null],
    ["question", true, 2, "cancelled", "Q", "none", 0, 0, false, null],
    ["question", true, 0, "done", "Q", "none", 0, 0, false, null],
    ["decision", true, 2, "open", "RULE-1", "none", 0, 0, false, null],
    ["decision", true, 0, "open", "RULE-2", "open", 0, 0, false, null],
    // A decision record that is no rule takes no answer in the service, so nothing is asked.
    ["decision", true, 2, "open", "D-REC", "none", 0, 0, false, NOT],
    ["decision", true, 0, "open", "D-REC", "open", 0, 0, false, DEP],
  ] as const)("%s operator %s options %i %s %s depends %s", (kind, operator, options, state, id, depends, red, map, asked, later) => {
    const under = row(id, state, { description: "1. Do it.", kind, waits_on_operator: operator, choices: choices(options), depends_on: DEPENDS[depends].map((d) => `alpha:${d}`) })
    const items = readPlan({ items: [under, ...OTHERS] }).items
    const found = sections(questionsOf(items, NOW, []), new Map())
    expect([
      projectRows(items, groups).find((p) => p.name === "alpha")!.needs,
      buildTree(items, "alpha", groups).groups.reduce((sum, g) => sum + g.counts.needs, 0),
      found.waiting.map((q) => q.item.id),
      found.later.map((q) => [q.item.id, q.later]),
    ]).toEqual([red, map, asked ? [id] : [], later ? [[id, later]] : []])
  })

  test("an item that waits for a task is a task, whatever its kind", () => {
    const items = readPlan({ items: [row("LANE", "open", { waits_on_operator: true, wait: "task" }), row("ASK", "open", { waits_on_operator: true, wait: "answer" })] }).items
    const found = sections(questionsOf(items, NOW, []), new Map())
    expect([found.unguided.map((q) => q.item.id), found.later.map((q) => q.item.id)]).toEqual([["LANE"], ["ASK"]])
  })

  test("a task without a guide still waits on the map, and stands apart in Questions", () => {
    const items = readPlan({ items: [row("T", "open", { kind: "operator_task", waits_on_operator: true })] }).items
    const found = sections(questionsOf(items, NOW, []), new Map())
    expect([projectRows(items, groups)[0]!.needs, found.waiting.length, found.unguided.map((q) => q.item.id)]).toEqual([1, 0, ["T"]])
  })

  test("an item with a saved answer stands under the answered ones, asked or not", () => {
    const items = readPlan({ items: [row("Q", "open", { waits_on_operator: true })] }).items
    const found = sections(questionsOf(items, NOW, []), new Map([["alpha:Q", {}]]))
    expect([found.waiting.length, found.later.length, found.answered.map((q) => q.item.id)]).toEqual([0, 0, ["Q"]])
  })
})
