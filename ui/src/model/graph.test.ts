import { describe, expect, test } from "vitest"
import ELK from "elkjs/lib/elk.bundled.js"
import { readGroups } from "@/data/groups"
import { readPlan } from "@/data/plan"
import { curve } from "./curve"
import type { Rect } from "./geometry"
import { itemView, ITEM_LIMIT, listOrder } from "./items"
import { chainLength, layoutGraph } from "./layout"
import { nextBox } from "./nav"
import { columnsFor, pack } from "./pack"
import { composeScene, linksOf, restLinks } from "./scene"
import { search } from "./search"
import { buildTree, NO_PHASE, OTHER } from "./tree"

const item = (id: string, state: string, track: string | null, deps: string[] = [], extra = {}) => ({
  project: "alpha",
  id,
  key: `alpha:${id}`,
  title: `Title of ${id}`,
  state,
  track,
  depends_on: deps.map((d) => (d.includes(":") ? d : `alpha:${d}`)),
  ...extra,
})

const items = readPlan({
  items: [
    item("S1", "done", "STORE"),
    item("S2", "open", "INDEX", ["S1"]),
    item("U1", "open", "SCREENS", ["S1", "S2"], { waits_on_operator: true, choices: { options: [{ id: "a", label: "A" }, { id: "b", label: "B" }] } }),
    item("U2", "claimed", "SCREENS", ["S2"]),
    item("U3", "open", null, ["U1"]),
    item("U4", "cancelled", "SCREENS", ["S1"]),
    item("L1", "done", "LOCKS"),
    item("X1", "open", null, ["U4"]),
    { ...item("N1", "open", "NOTES", ["S1"]), project: "field-notes", key: "field-notes:N1" },
  ],
}).items

const groups = readGroups({
  schema: 1,
  groups: [
    { id: "data", name: "Data", order: 1 },
    { id: "ui", name: "Interface", order: 2 },
    { id: "safe", name: "Security", order: 3 },
  ],
  phases: [
    { project: "alpha", phase: "STORE", group: "data" },
    { project: "alpha", phase: "INDEX", group: "data" },
    { project: "alpha", phase: "SCREENS", group: "ui" },
    { project: "alpha", phase: "LOCKS", group: "safe" },
  ],
  items: [{ key: "alpha:U3", phase: "SCREENS" }],
})

const tree = buildTree(items, "alpha", groups)
const elk = new ELK()
const layout = (input: Parameters<typeof layoutGraph>[1]) => layoutGraph((g) => elk.layout(g), input)

const overlaps = (a: Rect, b: Rect) =>
  a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height

function expectNoOverlap(rects: Rect[]) {
  rects.forEach((a, i) => rects.slice(i + 1).forEach((b) => expect(overlaps(a, b)).toBe(false)))
}

describe("UI-FLOW-MODEL: one home per item", () => {
  test("every item that is not cancelled stands in one phase of one group", () => {
    const homes = tree.groups.flatMap((g) => g.phases.flatMap((p) => p.items.map((i) => i.key)))
    expect(homes.sort()).toEqual(["alpha:L1", "alpha:S1", "alpha:S2", "alpha:U1", "alpha:U2", "alpha:U3", "alpha:X1"])
    expect(tree.groups.map((g) => g.id)).toEqual(["data", "ui", "safe", OTHER])
    expect(tree.place.get("alpha:U3")).toEqual({ group: "ui", phase: "SCREENS" })
    expect(tree.place.get("alpha:X1")).toEqual({ group: OTHER, phase: NO_PHASE })
  })

  test("counts equal a count over the data", () => {
    expect(tree.groups.find((g) => g.id === "ui")?.counts).toEqual({ open: 2, waiting: 2, missing: 0, running: 1, done: 0, total: 3, needs: 1 })
    expect(tree.groups.find((g) => g.id === "data")?.counts).toEqual({ open: 1, waiting: 0, missing: 1, running: 0, done: 1, total: 2, needs: 0 })
  })
})

describe("UI-FLOW-L1: the first view shows groups only", () => {
  test("one arrow per direction between two groups, with the number of dependencies", () => {
    expect(restLinks(tree, new Set()).map((l) => [l.source, l.target, l.count])).toEqual([["g:data", "g:ui", 3]])
  })

  test("boxes are the groups and do not overlap", async () => {
    const scene = await composeScene(tree, new Set(), { width: 1400, height: 800 }, layout)
    expect(scene.boxes.map((b) => [b.id, b.kind])).toEqual([["g:data", "group"], ["g:ui", "group"], ["g:safe", "group"], ["g:other", "group"]])
    expectNoOverlap(scene.boxes.map((b) => b.rect))
  })
})

describe("UI-FLOW-L2: an open group shows its phases in its area", () => {
  test("phases lie inside the area, nothing overlaps, other groups stay closed", async () => {
    const scene = await composeScene(tree, new Set(["data", "ui"]), { width: 1400, height: 800 }, layout, 0, () => false, new Set(["data"]))
    const area = scene.boxes.find((b) => b.id === "g:data")!
    expect(area.kind).toBe("area")
    const phases = scene.boxes.filter((b) => b.kind === "phase")
    expect(phases.map((p) => p.id).sort()).toEqual(["p:INDEX", "p:SCREENS", "p:STORE"])
    for (const phase of phases.filter((p) => p.group.id === "data")) {
      expect(phase.rect.x).toBeGreaterThanOrEqual(area.rect.x)
      expect(phase.rect.y).toBeGreaterThan(area.rect.y)
      expect(phase.rect.x + phase.rect.width).toBeLessThanOrEqual(area.rect.x + area.rect.width)
      expect(phase.rect.y + phase.rect.height).toBeLessThanOrEqual(area.rect.y + area.rect.height)
    }
    expectNoOverlap(phases.map((p) => p.rect))
    expectNoOverlap(scene.boxes.filter((b) => b.kind === "group" || b.kind === "area").map((b) => b.rect))
    expect(scene.boxes.filter((b) => b.kind === "group").map((b) => b.id)).toEqual(["g:safe", "g:other"])
  })

  test("at rest: arrows between groups and between the phases of one group", () => {
    expect(restLinks(tree, new Set(["data"]), false, new Set(["data"])).map((l) => [l.source, l.target, l.count]).sort()).toEqual([
      ["g:data", "g:ui", 3],
      ["p:STORE", "p:INDEX", 1],
    ])
  })

  test("UI-FLOW-CONNECTIONS: a phase's arrows into a closed group are bundled into one", () => {
    expect(linksOf(tree, new Set(["ui"]), "p:SCREENS").map((l) => [l.source, l.target, l.count])).toEqual([["g:data", "p:SCREENS", 3]])
    expect(linksOf(tree, new Set(["data"]), "p:STORE", new Set(["data"])).map((l) => [l.source, l.target]).sort()).toEqual([
      ["p:STORE", "g:ui"],
      ["p:STORE", "p:INDEX"],
    ])
  })
})

describe("UI-FLOW-L3: the items of a phase", () => {
  const many = readPlan({
    items: Array.from({ length: 200 }, (_, i) => item(`M${i}`, i < 60 ? "done" : "open", "BIG", i ? [`M${i - 1}`] : [])),
  }).items

  test("items not done come first", () => {
    expect(listOrder(many).at(-1)?.state).toBe("done")
    expect(listOrder(many)[0]?.state).toBe("open")
  })

  test("UI-FLOW-RUNS: a graph holds at most 150 items, counts the hidden ones and keeps the marked one", () => {
    const view = itemView(many, "alpha:M0")
    expect(view.shown).toHaveLength(ITEM_LIMIT)
    expect(view.hidden).toBe(50)
    expect(view.shown.some((i) => i.key === "alpha:M0")).toBe(true)
  })

  test("UI-FLOW-RUNS: a long chain is folded instead of becoming one line", async () => {
    const view = itemView(many, null)
    const result = await layout({
      nodes: view.shown.map((i) => ({ id: i.key, width: 232, height: 76 })),
      edges: view.links,
      aspect: 1.6,
      wrap: true,
    })
    expect(result.width / result.height).toBeLessThan(5)
    expectNoOverlap([...result.positions.values()].map((p) => ({ ...p, width: 232, height: 76 })))
  })
})

describe("placing", () => {
  test("UI-FLOW-RUNS: the longest chain is counted, also with a cycle", () => {
    const edge = (source: string, target: string) => ({ source, target })
    expect(chainLength([])).toBe(0)
    expect(chainLength([edge("a", "b"), edge("b", "c"), edge("a", "c")])).toBe(3)
    expect(chainLength([edge("a", "b"), edge("b", "a")])).toBe(2)
  })

  test("UI-FLOW-LAYOUT: the number of columns fits the shape of the view", () => {
    const cell = { width: 300, height: 140 }
    expect(columnsFor(9, cell, { width: 1600, height: 900 }, 60)).toBe(3)
    expect(columnsFor(9, cell, { width: 400, height: 900 }, 60)).toBeLessThanOrEqual(2)
    expect(columnsFor(1, cell, { width: 1600, height: 900 }, 60)).toBe(1)
  })

  test("UI-FLOW-LAYOUT: a box that grows keeps every box in its column and order, without overlap", () => {
    const sizes = Array.from({ length: 8 }, (_, i) => ({ id: `b${i}`, width: 300, height: 140 }))
    const before = pack(sizes, 3, 60)
    const grown = sizes.map((s) => (s.id === "b1" ? { ...s, width: 700, height: 500 } : s))
    const after = pack(grown, 3, 60)
    expectNoOverlap(grown.map((s) => ({ ...s, ...after.positions.get(s.id)! })))
    const column = (positions: typeof before.positions, i: number) =>
      [...positions].filter(([id]) => Number(id.slice(1)) % 3 === i).map(([id]) => id)
    for (const i of [0, 1, 2]) expect(column(after.positions, i)).toEqual(column(before.positions, i))
    expect(after.positions.get("b0")!.y).toBe(before.positions.get("b0")!.y)
    expect(after.positions.get("b4")!.y).toBeGreaterThan(before.positions.get("b4")!.y)
  })

  test("arrows of the two directions do not lie on each other", () => {
    const a = { x: 0, y: 0, width: 100, height: 50 }
    for (const b of [{ x: 160, y: 0, width: 100, height: 50 }, { x: 0, y: 120, width: 100, height: 50 }, { x: 600, y: 0, width: 100, height: 50 }]) {
      expect(curve(a, b)).not.toContain("NaN")
      const points = (path: string) => path.match(/-?[\d.]+,-?[\d.]+/g)!.sort()
      expect(points(curve(a, b))).not.toEqual(points(curve(b, a)))
    }
  })
})

describe("UI-FLOW-NAV: keyboard and search", () => {
  const boxes = [
    { id: "a", x: 0, y: 0, width: 100, height: 50 },
    { id: "b", x: 160, y: 0, width: 100, height: 50 },
    { id: "c", x: 0, y: 120, width: 100, height: 50 },
  ]

  test("arrow keys go to the nearest box in that direction", () => {
    expect(nextBox(boxes, "a", "ArrowRight")).toBe("b")
    expect(nextBox(boxes, "a", "ArrowDown")).toBe("c")
    expect(nextBox(boxes, "c", "ArrowUp")).toBe("a")
    expect(nextBox(boxes, "b", "ArrowLeft")).toBe("a")
    expect(nextBox(boxes, "a", "ArrowLeft")).toBeNull()
  })

  test("search by id and title needs two letters, finds at most 20 and leaves cancelled out", () => {
    expect(search(items, "u", null)).toEqual([])
    expect(search(items, "u1", null).map((i) => i.key)).toEqual(["alpha:U1"])
    expect(search(items, "title of", null).length).toBe(8)
    expect(search(items, "n1", "alpha").map((i) => i.key)).toEqual(["field-notes:N1"])
    const many = readPlan({ items: Array.from({ length: 50 }, (_, i) => item(`Q${i}`, "open", "A")) }).items
    expect(search(many, "q", null)).toEqual([])
    expect(search(many, "title", null)).toHaveLength(20)
  })
})
