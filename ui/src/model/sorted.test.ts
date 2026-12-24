import { describe, expect, test } from "vitest"
import ELK from "elkjs/lib/elk.bundled.js"
import { readGroups } from "@/data/groups"
import { readPlan } from "@/data/plan"
import { hrefOf, parseHash, projectRoute } from "@/lib/route"
import type { Rect } from "./geometry"
import { indexItems, waitsFor } from "./details"
import { jumpTo } from "./jump"
import { layoutGraph } from "./layout"
import { composeScene, linksOf, restLinks } from "./scene"
import { buildTree, ofProject, OTHER } from "./tree"
import { liftFor, showOpened } from "./view"

const item = (id: string, state: string, track: string | null, deps: string[] = [], extra = {}) => ({
  project: "alpha",
  id,
  key: `alpha:${id}`,
  title: `Title of ${id}`,
  state,
  track,
  depends_on: deps.map((d) => `alpha:${d}`),
  ...extra,
})
const read = (items: unknown[]) => readPlan({ items }).items
const grouped = (groups: string[], phases: Record<string, string>, extra = {}) =>
  readGroups({
    schema: 1,
    groups: groups.map((id, order) => ({ id, name: id, order })),
    phases: Object.entries(phases).map(([phase, group]) => ({ project: "alpha", phase, group })),
    ...extra,
  })

const items = read([
  item("OLD-1", "done", "OLD"),
  item("S1", "done", "STORE"),
  item("S2", "open", "STORE", ["S1"]),
  item("S3", "claimed", "STORE"),
  item("S4", "in_review", "STORE"),
  item("S5", "open", "STORE", ["S2"]),
  item("S6", "open", "STORE", [], { waits_on_operator: true }),
  item("RULE-1", "open", "STORE", [], { kind: "decision", waits_on_operator: true }),
  item("S8", "cancelled", "STORE"),
  item("MADE", "done", "MADE"),
  item("NEXT", "open", "NEXT", ["MADE"]),
  item("LAST", "done", "LAST"),
  item("LOOSE", "open", "LOOSE"),
])
const file = grouped(["old", "data"], { OLD: "old", STORE: "data", MADE: "data", NEXT: "data", LAST: "data" })
const tree = buildTree(items, "alpha", file)
const elk = new ELK()
const layout = (input: Parameters<typeof layoutGraph>[1]) => layoutGraph((g) => elk.layout(g), input)
const view = { width: 1400, height: 800 }
const none = new Set<string>()
const data = new Set(["data"])
const scene = (unfolded: Set<string>) => composeScene(tree, data, view, layout, 0, () => false, unfolded)

const overlaps = (a: Rect, b: Rect) => a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
const within = (a: Rect, b: Rect) => a.x >= b.x && a.y >= b.y && a.x + a.width <= b.x + b.width && a.y + a.height <= b.y + b.height

describe("G1: four counts that add up", () => {
  test("done, in work, waiting for an item or the owner, and missing", () => {
    const phase = tree.groups.find((g) => g.id === "data")!.phases.find((p) => p.name === "STORE")!
    expect(phase.counts).toMatchObject({ done: 1, running: 2, waiting: 2, missing: 2, total: 7 })
  })

  test("groups and the unsorted add up to the project, without cancelled items", () => {
    const sum = (key: "done" | "running" | "waiting" | "missing" | "total") => tree.groups.reduce((n, g) => n + g.counts[key], 0)
    for (const key of ["done", "running", "waiting", "missing", "total"] as const) expect(tree.counts[key]).toBe(sum(key))
    expect(tree.counts.total).toBe(items.length - 1)
    expect(tree.counts.done + tree.counts.running + tree.counts.waiting + tree.counts.missing).toBe(tree.counts.total)
  })
})

describe("G5: finished groups stand last", () => {
  test("after the others and grey, the unsorted still behind them; the rest keep order and colour", () => {
    expect(tree.groups.map((g) => [g.id, g.hue])).toEqual([["data", 1], ["old", -1], [OTHER, -1]])
  })
})

describe("G7: names, and entries for what is not there", () => {
  test("a phase without a title takes the title of its item, and stray entries change nothing", () => {
    const list = read([item("STORE", "open", "STORE"), item("STORE-1", "open", "STORE")])
    const stray = grouped(["data", "empty"], { STORE: "data", GONE: "empty" }, { items: [{ key: "alpha:NOT-THERE", phase: "STORE", shown: "not-sorted-yet" }] })
    const made = buildTree(list, "alpha", stray)
    expect(made.groups.map((g) => g.id)).toEqual(["data"])
    expect(made.groups[0]!.phases).toMatchObject([{ name: "STORE", title: "Title of STORE", counts: { total: 2 } }])
    expect(stray.unreadable).toBe(0)
  })
})

describe("G4: finished phases are one box", () => {
  test("only unfinished phases are drawn beside the box, which opens the others below it", async () => {
    const closed = await scene(none)
    expect(closed.boxes.filter((b) => b.kind === "phase").map((b) => b.id).sort()).toEqual(["p:NEXT", "p:STORE"])
    expect(closed.boxes.find((b) => b.kind === "fold")).toMatchObject({ id: "f:data", finished: 2, unfolded: false })
    const open = await scene(data)
    const phases = open.boxes.filter((b) => b.kind === "phase")
    expect(phases.map((b) => b.id).sort()).toEqual(["p:LAST", "p:MADE", "p:NEXT", "p:STORE"])
    const fold = open.boxes.find((b) => b.kind === "fold")!
    const area = open.boxes.find((b) => b.id === "g:data")!
    for (const box of [fold, ...phases]) expect(within(box.rect, area.rect)).toBe(true)
    for (const phase of phases) {
      if (["p:MADE", "p:LAST"].includes(phase.id)) expect(phase.rect.y).toBeGreaterThanOrEqual(fold.rect.y + fold.rect.height)
      else expect(phase.rect.y + phase.rect.height).toBeLessThanOrEqual(fold.rect.y)
    }
    const boxes = [fold, ...phases]
    boxes.forEach((a, i) => boxes.slice(i + 1).forEach((b) => expect(overlaps(a.rect, b.rect)).toBe(false)))
  })

  test("a group of finished phases only is its one box", async () => {
    const made = await composeScene(tree, new Set(["old"]), view, layout)
    expect(made.boxes.filter((b) => b.group.id === "old").map((b) => b.kind)).toEqual(["area", "fold"])
  })

  test("arrows of a folded phase end at the box of the finished ones", () => {
    const ends = (links: { source: string; target: string }[]) => links.map((l) => `${l.source}>${l.target}`).sort()
    expect(ends(restLinks(tree, data, true, none))).toContain("f:data>p:NEXT")
    expect(ends(restLinks(tree, data, true, data))).toContain("p:MADE>p:NEXT")
    expect(ends(linksOf(tree, data, "f:data", none))).toEqual(["f:data>p:NEXT"])
    expect(ends(linksOf(tree, data, "p:NEXT", none))).toEqual(["f:data>p:NEXT"])
  })
})

test("G4: the address keeps which finished phases are open", () => {
  const route = projectRoute("alpha", { open: ["data"], unfolded: ["data", "a,b"] })
  expect(hrefOf(route)).toBe("#/project/alpha?open=data&done=data,a%2Cb")
  expect(parseHash(hrefOf(route))).toEqual(route)
  expect(parseHash("#/project/alpha?open=data").page === "project" && parseHash("#/project/alpha?open=data")).not.toHaveProperty("unfolded")
})

test("G1: 3,000 items in 100 phases of 14 groups are grouped, drawn and opened within a second", async () => {
  const many = read(
    Array.from({ length: 3000 }, (_, i) =>
      item(`I${i}`, i % 100 < 40 || i % 7 === 0 ? "done" : "open", `P${i % 100}`, i >= 100 ? [`I${i - 100}`, `I${i - 1}`] : []),
    ),
  )
  const names = Array.from({ length: 14 }, (_, g) => `g${g}`)
  const wide = grouped(names, Object.fromEntries(Array.from({ length: 100 }, (_, p) => [`P${p}`, `g${p % 14}`])))
  const start = performance.now()
  const made = buildTree(many, "alpha", wide)
  const closed = await composeScene(made, none, view, layout)
  await composeScene(made, new Set([made.groups[0]!.id]), view, layout, 0, () => false, new Set([made.groups[0]!.id]))
  expect(performance.now() - start).toBeLessThan(1000)
  expect(closed.boxes).toHaveLength(14)
  expect(made.counts.total).toBe(3000)
})

describe("G1: one rule for the count and the details", () => {
  test("an open decision of the owner counts as waiting, and its details wait for the owner", () => {
    const list = read([item("CHOOSE", "open", "STORE", [], { kind: "decision", waits_on_operator: true })])
    expect(buildTree(list, "alpha", file).counts).toMatchObject({ waiting: 1, missing: 0, needs: 0 })
    expect(waitsFor(list[0]!, indexItems(list)).owner).toBe(true)
  })

  test("an item in two rows counts once, in the place its address opens", () => {
    const plan = readPlan({ items: [item("S", "open", "STORE"), item("T", "open", "STORE"), item("S", "done", "OLD")] })
    const made = buildTree(plan.items, "alpha", file)
    expect(plan.unreadable).toBe(0)
    expect(made.counts).toMatchObject({ total: 2, done: 1 })
    expect(made.groups.map((g) => [g.id, g.counts.total])).toEqual([["data", 1], ["old", 1]])
    for (const group of made.groups) expect(group.phases.reduce((n, p) => n + p.counts.total, 0)).toBe(group.counts.total)
    const shown = indexItems(plan.items).byKey.get("alpha:S")!
    expect(jumpTo(shown, file, { page: "projects" })).toMatchObject({ phase: "OLD", open: ["old"] })
    expect(made.place.get("alpha:S")).toEqual({ group: "old", phase: "OLD" })
  })
})

test("G4: a link or a search result keeps the finished phases that are open", () => {
  const from = projectRoute("alpha", { open: ["old", "data"], unfolded: ["old"] })
  const found = (id: string) => items.find((i) => i.id === id)!
  expect(jumpTo(found("S2"), file, from)).toMatchObject({ phase: "STORE", unfolded: ["old"] })
  expect(jumpTo(found("S8"), file, from)).toMatchObject({ item: "S8", unfolded: ["old"] })
  expect(jumpTo(found("S2"), file, { ...from, project: "beta" })).not.toHaveProperty("unfolded")
  expect(jumpTo(found("S2"), file, { page: "pulls" })).not.toHaveProperty("unfolded")
  // Groups without a phase in this project are not written again.
  const stale = ofProject(projectRoute("alpha", { open: ["gone", "empty", OTHER], unfolded: ["empty", "old"] }), items, grouped(["old", "data", "empty"], { OLD: "old", STORE: "data" }))
  expect(stale).toMatchObject({ open: [OTHER], unfolded: ["old"] })
  expect(jumpTo(found("S2"), file, stale)).toMatchObject({ open: [OTHER, "data"], unfolded: ["old"] })
})

test("G4: opened finished phases move up into the view, their box never out of it", () => {
  expect(liftFor(500, 700, 40, 800)).toBe(0)
  expect(liftFor(500, 900, 40, 800)).toBe(100)
  expect(liftFor(500, 3000, 40, 800)).toBe(460)
  expect(liftFor(20, 900, 40, 800)).toBe(0)
})

test("G4: the row of opened phases moves sideways into the view where it fits, else shows its start", () => {
  const size = { width: 1440, height: 900 }
  const at = { x: 0, y: 0, zoom: 1 }
  const row = (from: number, cards: number) => Array.from({ length: cards }, (_, i) => ({ x: from + i * 252, y: 170, width: 232, height: 132 }))
  const head = { x: 40, y: 100, width: 800, height: 48 }
  expect(showOpened(at, head, row(40, 3), size)).toEqual(at)
  // The last of three is cut off by 25 px.
  expect(showOpened(at, head, row(729, 3), size)).toEqual({ ...at, x: -45 })
  expect(showOpened(at, head, row(-100, 3), size)).toEqual({ ...at, x: 120 })
  expect(showOpened(at, head, row(400, 6), size)).toEqual({ ...at, x: -380 })
})

test("G4: a row with less than the margin to spare stands in the middle and is not cut off", () => {
  const at = { x: 0, y: 0, zoom: 1 }
  const head = { x: 40, y: 100, width: 800, height: 48 }
  const row = [{ x: 400, y: 170, width: 1432.6, height: 132 }]
  expect(showOpened(at, head, row, { width: 1440, height: 900 }).x).toBeCloseTo(3.7 - 400)
})
