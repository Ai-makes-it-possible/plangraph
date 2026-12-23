import { describe, expect, test } from "vitest"
import { readGroups } from "@/data/groups"
import { readPlan } from "@/data/plan"
import { fullOrder, step } from "./order"
import { orderRows, projectRows } from "./projects"

const items = readPlan({
  items: [
    ["delta", "open"],
    ["beta", "open"],
    ["beta", "open"],
    ["alpha", "open"],
    ["done-long-ago", "done"],
    ["quiet", "open"],
    ["gamma", "open"],
  ].map(([project, state], i) => ({ project, key: `${project}:${i}`, state })),
}).items
const groups = readGroups({
  schema: 1,
  groups: [],
  projects: [{ project: "gamma", order: 1 }, { project: "quiet", order: 2, hidden: true }],
})
const saved = (order: string[], seq = 4) => ({ order, login: "alex", at: "2030-01-02T10:00:00Z", seq })
const drawn = (listed: string[] | null) => orderRows(projectRows(items, groups), listed, groups).map((r) => r.name)

describe("the order of the projects", () => {
  test("listed projects come first and the rest by name", () => {
    expect(drawn(["delta", "done-long-ago", "ghost", "beta"])).toEqual(["delta", "done-long-ago", "beta", "alpha", "gamma"])
  })

  test("until an order is saved the list shows the order of the groups file", () => {
    expect(drawn(null)).toEqual(["gamma", "beta", "alpha", "delta", "done-long-ago"])
    // The hidden project stands where the groups file puts it, and what only the start value names follows.
    const start = saved(["ghost", "alpha"], 0)
    expect(fullOrder(items, groups, start)).toEqual(["gamma", "quiet", "beta", "alpha", "delta", "done-long-ago", "ghost"])
    expect(fullOrder(items, groups, null)).toEqual(["gamma", "quiet", "beta", "alpha", "delta", "done-long-ago"])
  })

  test("the whole order keeps hidden, finished and unknown projects and adds the new ones by name", () => {
    expect(fullOrder(items, groups, saved(["delta", "quiet", "ghost", "beta"]))).toEqual([
      "delta", "quiet", "ghost", "beta", "alpha", "done-long-ago", "gamma",
    ])
  })

  test("up and down step over the drawn neighbour and stop at both ends", () => {
    const full = ["alpha", "quiet", "beta", "gamma"]
    const shown = ["alpha", "beta", "gamma"]
    expect(step(full, shown, "alpha", -1)).toBe(full)
    expect(step(full, shown, "gamma", 1)).toBe(full)
    expect(step(full, shown, "ghost", 1)).toBe(full)
    // The hidden project stays behind its neighbour and is part of what is sent.
    expect(step(full, shown, "beta", -1)).toEqual(["beta", "alpha", "quiet", "gamma"])
    expect(step(full, shown, "alpha", 1)).toEqual(["quiet", "beta", "alpha", "gamma"])
  })
})

test("projects that a saved order does not name follow by the name shown", () => {
  const named = readGroups({ schema: 1, groups: [], projects: [{ project: "alpha", name: "Zinc yard" }, { project: "gamma", name: "Anchor" }] })
  const listed = orderRows(projectRows(items, named), ["delta"], named).map((r) => r.name)
  expect(listed).toEqual(["delta", "gamma", "beta", "done-long-ago", "quiet", "alpha"])
  expect(fullOrder(items, named, saved(["delta"]))).toEqual(listed)
})
