import { describe, expect, test } from "vitest"
import { readGroups } from "@/data/groups"
import { readPlan } from "@/data/plan"
import { orderRows, projectRows, reorder } from "./projects"

const items = (project: string, ...states: string[]) =>
  states.map((state, i) => ({ project, id: `${i}`, key: `${project}:${i}`, state, priority: i }))

const asked = { waits_on_operator: true, choices: { options: [{ id: "a", label: "A" }, { id: "b", label: "B" }] } }

const plan = readPlan({
  items: [
    ...items("alpha", "open", "claimed", "in_review", "done", "cancelled"),
    ...items("big", "open", "open", "open", "open"),
    ...items("field-notes", "open"),
    ...items("finished", "done", "cancelled"),
    ...items("review-only", "in_review"),
    { project: "alpha", id: "w", key: "alpha:w", state: "open", ...asked },
    { project: "alpha", id: "d", key: "alpha:d", state: "done", ...asked },
  ],
}).items

const groups = readGroups({
  schema: 1,
  groups: [],
  projects: [{ project: "field-notes", order: 1, paused: "waits for the owner" }, { project: "review-only", order: 2 }],
})

describe("project rows", () => {
  const rows = new Map(projectRows(items_(), groups).map((r) => [r.name, r]))
  function items_() {
    return plan
  }

  test("counts equal a count over the data, cancelled left out", () => {
    expect(rows.get("alpha")).toMatchObject({ open: 2, running: 2, done: 2, total: 6, needs: 1, priority: 0, finished: false })
    expect(rows.get("finished")).toMatchObject({ open: 0, running: 0, done: 1, total: 1, priority: null, finished: true })
    expect(rows.get("field-notes")?.paused).toBe("waits for the owner")
  })

  test("the start order comes from groups.json, then most open items", () => {
    expect(orderRows([...rows.values()], null, groups).map((r) => r.name)).toEqual([
      "field-notes",
      "review-only",
      "big",
      "alpha",
      "finished",
    ])
  })

  test("a saved order wins and the other projects follow by name", () => {
    expect(orderRows([...rows.values()], ["finished", "gone", "big"], groups).map((r) => r.name)).toEqual([
      "finished",
      "big",
      "alpha",
      "field-notes",
      "review-only",
    ])
  })

  test("moving a project puts it past the target", () => {
    expect(reorder(["a", "b", "c", "d"], "a", "c")).toEqual(["b", "c", "a", "d"])
    expect(reorder(["a", "b", "c", "d"], "d", "b")).toEqual(["a", "d", "b", "c"])
    expect(reorder(["a", "b"], "a", "a")).toEqual(["a", "b"])
  })
})
