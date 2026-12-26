import { describe, expect, test } from "vitest"
import { readGroups } from "@/data/groups"
import { readPlan } from "@/data/plan"
import { deployedText, orderRows, projectRows, reorder } from "./projects"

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

test("deployment totals distinguish unreadable counts from a recorded zero", () => {
  const progress = readPlan({
    items: [],
    deployment_progress: {
      missing: { total: { done: 2, merged: 0, deployed: 0, nothing_to_deploy: 0, unknown: 2 } },
      recorded: { total: { done: 2, merged: 1, deployed: 0, nothing_to_deploy: 1, unknown: 0 } },
      partial: { total: { done: 2, merged: 0, deployed: 1, nothing_to_deploy: 0, unknown: 1 } },
      broken: { total: { done: 2, merged: 0, deployed: 2, nothing_to_deploy: 0, unknown: 2 } },
    },
  }).deploymentProgress
  expect(deployedText(progress.get("missing"), 2)).toEqual({ label: "Not known" })
  expect(deployedText(progress.get("recorded"), 2).label).toBe("0")
  expect(deployedText(progress.get("partial"), 2).label).toBe("1 recorded")
  expect(deployedText(progress.get("broken"), 2)).toEqual({ label: "Not known" })
  expect(deployedText(progress.get("recorded"), 3)).toEqual({ label: "Not known" })
})
