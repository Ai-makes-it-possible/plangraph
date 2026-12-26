import { describe, expect, test } from "vitest"
import { phaseKey, projectName, readGroups } from "@/data/groups"
import { readPlan } from "@/data/plan"
import { around, crosses } from "./around"
import { count, noCounts, waitsForOwner } from "./counts"
import type { Rect } from "./geometry"
import { layoutGraph } from "./layout"
import { projectRows } from "./projects"
import { buildTree, OTHER, placeOf, UNSORTED } from "./tree"
import { focusView } from "./view"

const item = (id: string, state: string, track: string | null, extra = {}) => ({
  project: "alpha",
  id,
  key: `alpha:${id}`,
  title: `Title of ${id}`,
  state,
  track,
  ...extra,
})

const wide = readGroups({
  schema: 1,
  groups: [
    { id: "data", name: "Data", long_name: "Where the data is kept", order: 1 },
    { id: "ui", name: "Screens", order: 2 },
  ],
  phases: [
    { project: "alpha", phase: "STORE", group: "data" },
    { project: "alpha", phase: "OLD-SCREENS", group: "ui", same_as: "SCREENS" },
    { project: "alpha", phase: "OLDER", group: "ui", same_as: "OLD-SCREENS" },
  ],
  items: [
    { key: "alpha:MOVED", phase: "STORE", confidence: "high", shown: "phase" },
    { key: "alpha:UNSURE", phase: "STORE", confidence: "low", shown: "not-sorted-yet" },
    { key: "alpha:UNSURE-LOOSE", phase: "LOOSE", confidence: "low", shown: "not-sorted-yet" },
  ],
  projects: [
    { project: "alpha", name: "The alpha tool", paused: true },
    { project: "beta", hidden: true, paused: false },
    { project: "gamma", finished: true, paused: "until spring" },
  ],
})

const items = readPlan({
  items: [
    item("STORE", "open", null, { title: "Keep every record" }),
    item("S1", "done", "STORE"),
    item("MOVED", "open", "ELSEWHERE"),
    item("A1", "open", "OLD-SCREENS"),
    item("A2", "open", "OLDER"),
    item("A3", "open", "SCREENS"),
    item("UNSURE", "open", "STORE"),
    item("UNSURE-LOOSE", "open", null),
    { ...item("B1", "open", null), project: "beta", key: "beta:B1" },
    { ...item("G1", "open", null), project: "gamma", key: "gamma:G1" },
  ],
}).items
const byId = (id: string) => items.find((i) => i.id === id)!

describe("point 1: the wider groups file", () => {
  test("long names, project names, hidden, finished and paused are read, each with a safe default", () => {
    expect(wide.groups.map((g) => g.longName)).toEqual(["Where the data is kept", null])
    expect(projectName(wide, "alpha")).toBe("The alpha tool")
    expect(projectName(wide, "beta")).toBe("beta")
    expect([...wide.projects.values()].map((p) => [p.hidden, p.finished, p.paused])).toEqual([
      [false, false, ""],
      [true, false, null],
      [false, true, "until spring"],
    ])
    expect(readGroups({ schema: 1, groups: [] }).projects.size).toBe(0)
  })

  test("hidden projects leave the list and finished ones stand with the finished", () => {
    expect(projectRows(items, wide).map((r) => [r.name, r.label, r.finished, r.paused])).toEqual([
      ["alpha", "The alpha tool", false, ""],
      ["gamma", "gamma", true, "until spring"],
    ])
  })

  test("the row in items[] wins over the track", () => {
    expect(placeOf(byId("MOVED"), wide)).toEqual({ group: "data", phase: "STORE" })
  })

  test("a phase named same_as another is one box with it, over two steps", () => {
    expect(wide.aliases.get(phaseKey("alpha", "OLDER"))).toBe("SCREENS")
    const ui = buildTree(items, "alpha", wide).groups.find((g) => g.id === "ui")!
    expect(ui.phases.map((p) => [p.name, p.counts.total])).toEqual([["SCREENS", 3]])
  })

  test("an item that is not sorted yet stands in the last group, whatever its phase", () => {
    expect(placeOf(byId("UNSURE"), wide)).toEqual({ group: OTHER, phase: UNSORTED })
    // A phase without a group is in that group already and keeps its box.
    expect(placeOf(byId("UNSURE-LOOSE"), wide)).toEqual({ group: OTHER, phase: "LOOSE" })
  })
})

describe("point 3: the group of the unsorted", () => {
  test("is called Not sorted yet and stands last, also when the file names it first", () => {
    const names = (file = wide) => buildTree(items, "alpha", file).groups.map((g) => g.name)
    expect(names()).toEqual(["Data", "Screens", "Not sorted yet"])
    const first = readGroups({ schema: 1, groups: [{ id: OTHER, name: "Misc", order: 0 }, { id: "data", name: "Data", order: 1 }], phases: [{ project: "alpha", phase: "STORE", group: "data" }] })
    expect(names(first)).toEqual(["Data", "Not sorted yet"])
  })
})

describe("point 5: who waits for the owner", () => {
  const twoOptions = { options: [{ id: "a", label: "A" }, { id: "b", label: "B" }] }
  const waiting = (state: string, extra = {}) => readPlan({ items: [item("W", state, "A", { waits_on_operator: true, choices: twoOptions, ...extra })] }).items[0]!

  test("only unfinished items that are no decision", () => {
    expect(waitsForOwner(waiting("open"))).toBe(true)
    expect(waitsForOwner(waiting("in_review", { kind: "question" }))).toBe(true)
    expect(waitsForOwner(waiting("done"))).toBe(false)
    expect(waitsForOwner(waiting("cancelled"))).toBe(false)
    expect(waitsForOwner(waiting("open", { kind: "decision" }))).toBe(false)
    const counts = noCounts()
    count(counts, waiting("open", { kind: "decision" }))
    expect(counts.needs).toBe(0)
  })
})

describe("point 6: phase titles", () => {
  test("a phase takes the title of the item of its name", () => {
    const tree = buildTree(items, "alpha", wide)
    const phase = (name: string) => tree.groups.flatMap((g) => g.phases).find((p) => p.name === name)!
    expect(phase("STORE").title).toBe("Keep every record")
    expect(phase("SCREENS").title).toBeNull()
  })
})

describe("point 4: arrows lead around boxes", () => {
  const box = (x: number, y: number): Rect => ({ x, y, width: 200, height: 100 })
  const points = (path: string) => path.match(/-?[\d.]+,-?[\d.]+/g)!.map((p) => p.split(",").map(Number) as [number, number])

  test("a box between two is gone around, and the two directions differ", () => {
    const [a, mid, b] = [box(0, 0), box(264, 0), box(528, 0)]
    expect(crosses([{ x: 200, y: 50 }, { x: 528, y: 50 }], [mid])).toBe(true)
    const path = around(a, b, [mid])!
    expect(crosses(points(path).map(([x, y]) => ({ x, y })), [a, mid, b])).toBe(false)
    expect(around(b, a, [mid])).not.toBe(path)
  })

  test("a way out of a ring of boxes is found", () => {
    const boxes = [box(264, 164), box(0, 0), box(264, 0), box(528, 0), box(0, 164), box(0, 328), box(264, 328)]
    const [from, ...others] = boxes
    const to = box(792, 164)
    const path = around(from!, to, [...others, box(528, 328)])!
    expect(crosses(points(path).map(([x, y]) => ({ x, y })), [...others, from!, to])).toBe(false)
  })
})

describe("point 7: what a step shows", () => {
  const cards = [0, 1, 2, 3].map((i) => ({ x: (i % 2) * 360, y: Math.floor(i / 2) * 232, width: 296, height: 168 }))
  const view = { width: 1200, height: 800 }
  const onScreen = (r: Rect, v: { x: number; y: number; zoom: number }) => {
    const x = Math.min(view.width, (r.x + r.width) * v.zoom + v.x) - Math.max(0, r.x * v.zoom + v.x)
    const y = Math.min(view.height, (r.y + r.height) * v.zoom + v.y) - Math.max(0, r.y * v.zoom + v.y)
    return x > 20 && y > 20
  }

  test("all of it while the text stays readable", () => {
    const all = focusView(cards, 0, view, 0.86)
    expect(all.zoom).toBeGreaterThanOrEqual(0.86)
    expect(cards.every((c) => onScreen(c, all))).toBe(true)
  })

  test("the selected part of a box larger than the view stays on screen", () => {
    const keep = { x: 1500, y: 2000, width: 232, height: 132 }
    const v = focusView([{ x: 0, y: 0, width: 2000, height: 3000 }, { x: 2064, y: 0, width: 296, height: 168 }], 0, view, 0.86, keep)
    expect(keep.x * v.zoom + v.x).toBeGreaterThanOrEqual(0)
    expect((keep.x + keep.width) * v.zoom + v.x).toBeLessThanOrEqual(view.width)
    expect((keep.y + keep.height) * v.zoom + v.y).toBeLessThanOrEqual(view.height)
  })

  test("a box that fits is not pushed off to show a neighbour", () => {
    const narrow = { width: 390, height: 576 }
    const rects = [{ x: 0, y: 0, width: 320, height: 548 }, { x: 384, y: 0, width: 296, height: 168 }]
    const v = focusView(rects, 0, narrow, 0.86)
    expect(rects[0]!.x * v.zoom + v.x).toBeGreaterThanOrEqual(0)
    expect((rects[0]!.x + rects[0]!.width) * v.zoom + v.x).toBeLessThanOrEqual(narrow.width)
  })

  test("an opened group stays fully visible when its neighbour is above it", () => {
    const size = { width: 390, height: 576 }
    const group = { x: 0, y: 200, width: 320, height: 548 }
    const v = focusView([group, { x: 0, y: 0, width: 296, height: 168 }], 0, size, 0.86)
    expect(v.zoom).toBeGreaterThanOrEqual(0.86)
    expect(group.y * v.zoom + v.y).toBeGreaterThanOrEqual(0)
    expect((group.y + group.height) * v.zoom + v.y).toBeLessThanOrEqual(size.height)
  })

  test("else the opened box at a readable size with a part of a neighbour, also when it is larger than the view", () => {
    for (const size of [{ width: 900, height: 600 }, { width: 900, height: 5000 }]) {
      // The neighbour column stands one gap away, to the right or to the left.
      for (const [x, others] of [[0, 964], [360, 0]] as const) {
        const rects = [{ x, y: 0, ...size }, { x: others, y: 0, width: 296, height: 168 }, { x: others, y: 6000, width: 296, height: 168 }]
        const v = focusView(rects, 0, view, 0.86)
        expect(v.zoom).toBeGreaterThanOrEqual(0.86)
        expect(onScreen(rects[1]!, v)).toBe(true)
        // The head of the opened box, where its name stands, is on screen.
        expect(rects[0]!.y * v.zoom + v.y).toBeGreaterThanOrEqual(0)
        expect(rects[0]!.x * v.zoom + v.x).toBeGreaterThanOrEqual(0)
      }
    }
  })
})

describe("point 7: an opened group is not wider than its limit", () => {
  test("a single column of unlinked boxes does not go beside a graph that leaves no room for it", async () => {
    // Stands in for the engine: the two linked boxes in one row, 520 wide.
    const engine = async () => ({
      id: "root",
      children: [
        { id: "a", x: 0, y: 0 },
        { id: "b", x: 288, y: 0 },
      ],
    })
    const nodes = ["a", "b", "c", "d"].map((id) => ({ id, width: 232, height: 132 }))
    const result = await layoutGraph(engine, { nodes, edges: [{ source: "a", target: "b" }], aspect: 4, maxWidth: 700 })
    expect(result.width).toBeLessThanOrEqual(700)
    for (const p of result.positions.values()) expect(p.x + 232).toBeLessThanOrEqual(700)
  })
})
