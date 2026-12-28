import { expect, test } from "vitest"
import { readPlan } from "@/data/plan"
import { hiddenWishCounts, openWishCount, wishesByProject, wishesOf } from "./wishes"

test("wishes come from the gate and use the older quote across a year boundary", () => {
  const { items } = readPlan({ items: [
    { project: "plangraph", key: "plangraph:OWNER-WISHES", id: "OWNER-WISHES", state: "open", depends_on: ["kit:undated", "kit:later", "kit:earlier"] },
    { project: "kit", key: "kit:later", id: "later", state: "open", description: 'His words: "Add a label" (01-02)\nState 2031-01-05: Waiting' },
    { project: "kit", key: "kit:undated", id: "undated", state: "open" },
    {
      project: "kit", key: "kit:earlier", id: "earlier", state: "done", depends_on: ["kit:finished", "kit:later", "kit:dropped"],
      description: 'His words: "Use a flap" (01-03); "Make it blue" (12-31)\r\nHe sees: A blue flap.\r\nState 2031-01-05: Waiting for a sample.',
      done_criteria: "Check: Open the box. Or: his word.",
    },
    { project: "kit", key: "kit:finished", id: "finished", state: "done" },
    { project: "kit", key: "kit:dropped", id: "dropped", state: "cancelled" },
    { project: "kit", key: "kit:WISH-STRAY", id: "WISH-STRAY", state: "open" },
  ] })
  const wishes = wishesOf(items)
  expect(wishes?.map((row) => row.item.id)).toEqual(["earlier", "later", "undated"])
  expect(wishes?.[0]).toMatchObject({
    words: '"Use a flap" (01-03); "Make it blue" (12-31)',
    result: "A blue flap.",
    check: "Open the box.",
    state: { date: "2031-01-05", text: "Waiting for a sample." },
    counts: { done: 1, total: 2 },
  })
})

test("any number of dated quotes sort by the earliest date and preserve a trailing period", () => {
  const words = '"Use paper" (01-03); "Make a flap" (01-04) and "Make it blue" (12-31).'
  const { items } = readPlan({ items: [
    { project: "plangraph", key: "plangraph:OWNER-WISHES", state: "open", depends_on: ["kit:label", "kit:flap"] },
    { key: "kit:label", project: "kit", state: "open", description: 'His words: "Add a label" (01-02)\nState 2031-01-05: Waiting' },
    { key: "kit:flap", project: "kit", state: "open", description: `His words: ${words}\nState 2031-01-05: Waiting` },
  ] })
  expect(wishesOf(items)?.map((row) => row.item.key)).toEqual(["kit:flap", "kit:label"])
  expect(wishesOf(items)?.[0]).toMatchObject({ words, oldest: "2030-12-31" })
})

test("a leap-day quote uses the latest leap day on or before the state", () => {
  const words = '"Use a flap" (02-29)'
  const { items } = readPlan({ items: [
    { project: "plangraph", key: "plangraph:OWNER-WISHES", state: "open", depends_on: ["kit:flap"] },
    { key: "kit:flap", project: "kit", state: "open", description: `His words: ${words}\nState 2101-01-05: Waiting` },
  ] })
  expect(wishesOf(items)?.[0]).toMatchObject({ words, oldest: "2096-02-29" })
})

test("the newest valid state date supplies the state text and quote year", () => {
  const { items } = readPlan({ items: [
    { project: "plangraph", key: "plangraph:OWNER-WISHES", state: "open", depends_on: ["kit:flap"] },
    {
      key: "kit:flap", project: "kit", state: "open",
      description: 'His words: "Use a flap" (01-03)\nState of the sample is under review.\nState 2030-01-06: Sketching.\nState 2031-01-05: Waiting.\nState 2031-01-05: Ready.\nState 2031-02-30: Invalid.\nState 2030-12-31: Older.',
    },
  ] })
  expect(wishesOf(items)?.[0]).toMatchObject({
    state: { date: "2031-01-05", text: "Ready." }, oldest: "2031-01-03",
  })
})

test("malformed fields fall back independently without dropping the wish", () => {
  const { items } = readPlan({ items: [
    { project: "plangraph", key: "plangraph:OWNER-WISHES", id: "OWNER-WISHES", state: "open", depends_on: ["kit:bad"] },
    {
      project: "kit", key: "kit:bad", id: "bad", state: "open",
      description: 'His words: "Use a flap" (02-30)\nHe sees: A flap.\nState 2031-02-30: Waiting.',
      done_criteria: "Check: Open the box.",
    },
  ] })
  expect(wishesOf(items)).toMatchObject([{
    words: null, result: "A flap.", check: null, state: null, counts: { done: 0, total: 0 },
  }])
})

test("an empty gate is distinct from a plan with no gate", () => {
  const { items } = readPlan({ items: [{ project: "plangraph", key: "plangraph:OWNER-WISHES", id: "OWNER-WISHES", state: "open" }] })
  expect(wishesOf(items)).toEqual([])
  expect(wishesOf([])).toBeNull()
})

test("wishes have one project, with an unknown named project falling back to the key", () => {
  const { items } = readPlan({ items: [
    { project: "plangraph", key: "plangraph:OWNER-WISHES", state: "open", depends_on: ["alpha:a", "alpha:b", "alpha:c"] },
    { project: "alpha", key: "alpha:a", state: "open", description: "Project: beta" },
    { project: "alpha", key: "alpha:b", state: "open" },
    { project: "alpha", key: "alpha:c", state: "open", description: "Project: missing" },
    { project: "beta", key: "beta:work", state: "open" },
  ] })
  const grouped = wishesByProject(items)
  expect(grouped.get("beta")?.map((row) => row.item.id)).toEqual(["a"])
  expect(grouped.get("alpha")?.map((row) => [row.item.id, row.unknownProject])).toEqual([["b", undefined], ["c", "missing"]])
})

test("visible and hidden project counts account for all open wishes", () => {
  const { items } = readPlan({ items: [
    { project: "plangraph", key: "plangraph:OWNER-WISHES", state: "open", depends_on: ["kit:a", "box:b", "box:c", "tray:d"] },
    { project: "kit", key: "kit:a", state: "open" },
    { project: "box", key: "box:b", state: "claimed" },
    { project: "box", key: "box:c", state: "open" },
    { project: "tray", key: "tray:d", state: "cancelled" },
  ] })
  const grouped = wishesByProject(items)
  const hidden = hiddenWishCounts(grouped, ["kit"])
  expect(hidden).toEqual([["box", 2]])
  expect(openWishCount(grouped.get("kit")) + hidden.reduce((sum, [, count]) => sum + count, 0)).toBe(openWishCount(wishesOf(items)!))
  expect(hiddenWishCounts(grouped, ["kit", "box"])).toEqual([])
})
