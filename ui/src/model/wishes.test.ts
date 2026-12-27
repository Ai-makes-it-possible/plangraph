import { expect, test } from "vitest"
import { readPlan } from "@/data/plan"
import { wishesOf } from "./wishes"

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
