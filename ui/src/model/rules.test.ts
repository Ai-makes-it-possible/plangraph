import { describe, expect, test } from "vitest"
import { readAgents } from "@/data/agents"
import { readGroups, resolvePhase } from "@/data/groups"
import { readPlan } from "@/data/plan"
import { day } from "@/lib/format"
import { hrefOf, parseHash, projectRoute } from "@/lib/route"
import { indexItems } from "./details"
import { listOrder } from "./items"
import { layoutGraph, type LayoutInput } from "./layout"
import { hostCards, meters } from "./now"
import { groupPulls } from "./pulls"
import { composeScene, linkPath, restLinks, ROWS_OVER } from "./scene"
import { buildTree, OTHER } from "./tree"
import { PINNED, pinnedNames } from "./view"

const item = (id: string, extra = {}) => ({ project: "alpha", id, key: `alpha:${id}`, title: `Title of ${id}`, state: "open", track: "STORE", ...extra })
const items = (entries: object[]) => readPlan({ items: entries }).items
const groups = (over: object) => readGroups({ schema: 1, groups: [{ id: "a", name: "A" }, { id: "b", name: "B" }], ...over })

describe("names of open groups", () => {
  const size = { width: 390, height: 600 }
  const area = (id: string, x: number) => ({ id, rect: { x, y: 0, width: 272, height: 4000 } })
  type Bar = { left: number; width: number; top: number }
  const onView = (bar: Bar) => bar.left >= 0 && bar.left + bar.width <= size.width && bar.top >= 0 && bar.top < size.height && bar.width >= 160

  test("a narrow group is named when its head is out of view, at every zoom", () => {
    // Below zoom 0.1 no bar would be needed; it is shown there too, by choice.
    for (const zoom of [0.05, 0.3, 0.6, 1]) {
      const bars = pinnedNames([area("g:a", 0)], { zoom, x: 100, y: -100 * zoom - 8 }, size)
      expect(bars, `${zoom}`).toHaveLength(1)
      expect(onView(bars[0] as Bar), `${zoom}`).toBe(true)
    }
  })

  test("also when only its last row is left, or its head is cut off at the right edge", () => {
    for (const view of [{ zoom: 0.3, x: 100, y: 20 - 4000 * 0.3 }, { zoom: 0.3, x: 370, y: 10 }, { zoom: 0.3, x: -60, y: 10 }]) {
      const bars = pinnedNames([area("g:a", 0)], view, size)
      expect(bars, JSON.stringify(view)).toHaveLength(1)
      expect(onView(bars[0] as Bar), JSON.stringify(view)).toBe(true)
    }
  })

  test("the names of narrow neighbours do not lie on one another", () => {
    const bars = pinnedNames([area("g:a", 0), area("g:b", 336)], { zoom: 0.3, x: 10, y: -300 }, size) as (Bar & { id: string })[]
    expect(bars.map((b) => b.id).sort()).toEqual(["g:a", "g:b"])
    const [one, two] = bars as Bar[] as [Bar, Bar]
    expect(Math.abs(one.top - two.top) >= 36 || one.left + one.width <= two.left || two.left + two.width <= one.left).toBe(true)
  })

  test("bars that do not all fit stay inside the view, and the group the reader is in keeps its own", () => {
    const low = { width: 390, height: 60 }
    // Three narrow areas with one top edge: their bars want one place. The middle of the view is in "g:c".
    const areas = [area("g:a", -700), area("g:b", -350), area("g:c", 0)]
    const bars = pinnedNames(areas, { zoom: 0.1, x: 170, y: -100 }, low)
    for (const bar of bars) expect(bar.top + PINNED).toBeLessThanOrEqual(low.height)
    expect(bars.map((b) => b.id)).toContain("g:c")
    expect(bars.length).toBeLessThan(3)
  })
})

describe("an overtaken scene", () => {
  test("lays out no further group", async () => {
    const list = items(["a", "b"].flatMap((g) => [item(`${g}1`, { track: `${g}1` }), item(`${g}2`, { track: `${g}2`, depends_on: [`alpha:${g}1`] })]))
    const file = groups({ phases: ["a", "b"].flatMap((g) => [1, 2].map((n) => ({ project: "alpha", phase: `${g}${n}`, group: g }))) })
    let obsolete = false
    let layouts = 0
    const layout = (input: LayoutInput) => {
      layouts++
      // A newer request arrives while the first group is laid out.
      obsolete = true
      return layoutGraph(() => Promise.resolve({ id: "root", children: input.nodes.map((n, i) => ({ id: n.id, x: i * 300, y: 0 })) }), input)
    }
    await composeScene(buildTree(list, "alpha", file), new Set(["a", "b"]), { width: 1440, height: 800 }, layout, 0, () => obsolete).catch(() => {})
    expect(layouts).toBe(1)
  })
})

describe("the box of the unsorted", () => {
  const file = groups({
    phases: [{ project: "alpha", phase: "STORE", group: "a" }, { project: "alpha", phase: "to be placed", same_as: "STORE" }],
    items: [{ key: "alpha:U", phase: "STORE", shown: "not-sorted-yet" }],
  })
  const made = buildTree(items([item("R"), item("U")]), "alpha", file).groups.find((g) => g.id === OTHER)!.phases[0]!

  test("has a name no file entry can have, also in the address", () => {
    expect(resolvePhase(file, "alpha", made.name)).toBe(made.name)
    expect(parseHash(hrefOf(projectRoute("alpha", { phase: made.name })))).toMatchObject({ phase: made.name })
    expect(parseHash("#/project/alpha")).toMatchObject({ phase: null })
  })

  test("is still called to be placed", () => {
    expect((made as { label?: string }).label).toBe("to be placed")
  })
})

describe("arrows inside a large group", () => {
  const count = ROWS_OVER + 3
  const list = items(Array.from({ length: count }, (_, i) => item(`P${i}`, { track: `P${i}`, depends_on: i ? [`alpha:P${i - 1}`] : [] })))
  const tree = buildTree(list, "alpha", readGroups({ schema: 1, groups: [] }))
  const open = new Set([OTHER])

  test("are there with all links asked for, as curves without a route around boxes", async () => {
    expect(restLinks(tree, open)).toEqual([])
    const all = restLinks(tree, open, true)
    expect(all).toHaveLength(count - 1)
    const scene = await composeScene(tree, open, { width: 1440, height: 800 })
    const rects = new Map(scene.boxes.map((b) => [b.id, b.rect]))
    for (const link of all) expect(linkPath(scene, rects, link)).toMatch(/^M[^MQLC]+Q[^MQLC]+$/)
  })
})

describe("tables of a file", () => {
  test("a missing table is empty; null is a broken file", () => {
    expect(groups({}).unreadable).toBe(0)
    for (const table of ["groups", "phases", "items", "projects"]) expect(() => groups({ [table]: null }), table).toThrow()
    expect(() => readAgents({ hosts: [{ host: "h", failed_sources: null }] })).toThrow()
  })

  test("agents given as null are said of their host alone", () => {
    const file = readAgents({ hosts: [{ host: "a", readable: true, agents: null }, { host: "b", readable: true }] })
    const cards = hostCards(file, [], indexItems([]))
    expect(cards.map((c) => [c.host, c.readable, c.reason])).toEqual([
      ["b", true, null],
      ["a", false, "Its agents could not be read."],
    ])
  })

  test("hosts of the plan given as null are not an empty list without a word", () => {
    expect(readPlan({ items: [] })).toMatchObject({ fleetUnread: false })
    expect(readPlan({ items: [], fleet: { hosts: [] } })).toMatchObject({ fleetUnread: false })
    expect(readPlan({ items: [], fleet: { hosts: null } })).toMatchObject({ fleetUnread: true })
  })
})

test("each of CPU, memory and disk comes from the resources, else the fleet sample, else is not measured", () => {
  const none = { used: null, allowed: null, total: null }
  const resources = { cores: { used: null, allowed: 6, total: 12 }, memoryGb: none, diskGb: { used: 400, allowed: 700, total: 900 }, places: none }
  const texts = (load: { cpu: string | null; ram: string | null; disk: string | null }) => (meters as (...a: unknown[]) => { text: string }[])(resources, load).map((m) => m.text)
  expect(texts({ cpu: "40 %", ram: "12.0 GB", disk: "200.0 GB" })).toEqual([
    "older sample: 40 % of CPU in use, 6 cores allowed, machine has 12",
    "older sample: 12.0 GB free, machine size not measured",
    "400 of 700 GB disk, machine has 900",
    "not measured",
  ])
  expect(texts({ cpu: null, ram: null, disk: null })[1]).toBe("not measured")
})

describe("times with an offset", () => {
  test("are shown converted to UTC", () => {
    expect(day("2030-01-02T01:30:00+02:00")).toBe("2030-01-01 23:30")
    expect(day("2030-01-02T01:30:00-0330")).toBe("2030-01-02 05:00")
    expect(day("2030-01-02T01:30:00")).toBe("2030-01-02 01:30")
    expect(day("2030-01-02")).toBe("2030-01-02")
    expect(day("soon")).toBeNull()
  })

  test("are ordered by the moment, not by their text", () => {
    const early = "2030-01-02T11:00:00+03:00"
    const late = "2030-01-02T09:00:00Z"
    const pull = (number: number, openedAt: string | null) => ({ number, title: "", url: null, author: null, items: [], openedAt, updatedAt: null, waitsFor: "draft" as const, detail: null, queuePosition: null, itemsIncomplete: false })
    expect(groupPulls([pull(1, null), pull(2, late), pull(3, early)])[0]!.pulls.map((p) => p.number)).toEqual([3, 2, 1])
    const changed = items([item("A", { updated_at: early }), item("B", { updated_at: late }), item("C")])
    expect(listOrder(changed).map((i) => i.id)).toEqual(["B", "A", "C"])
  })
})
