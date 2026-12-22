import { describe, expect, test } from "vitest"
import { readGroups } from "@/data/groups"
import { readPlan } from "@/data/plan"
import { chosen, search } from "./search"
import { buildTree, plainTitle } from "./tree"

const item = (id: string, title: string, track: string | null) => ({ project: "alpha", id, key: `alpha:${id}`, title, state: "open", track })
const long = "Keep every record of the house in one place for good"

const file = readGroups({
  schema: 1,
  groups: [{ id: "data", name: "Data" }],
  phases: [
    { project: "alpha", phase: "STORE", group: "data", title: "Records" },
    { project: "alpha", phase: "INDEX", group: "data", title: "Lookups" },
    { project: "alpha", phase: "CACHE", group: "data" },
    { project: "alpha", phase: "BARE", group: "data", title: 7 },
    { project: "alpha", phase: "OLD-STORE", group: "data", same_as: "STORE", title: "The old records" },
  ],
})
const items = readPlan({
  items: [item("STORE", long, "STORE"), item("CACHE", "Answer twice asked things at once", "CACHE"), item("OLD-STORE", "The store of before", "OLD-STORE"), item("I-1", "one", "INDEX"), item("B-1", "two", "BARE")],
}).items

describe("plain phase names", () => {
  const phases = buildTree(items, "alpha", file).groups.flatMap((g) => g.phases)
  const of = (name: string) => {
    const phase = phases.find((p) => p.name === name)!
    return [phase.title, phase.full]
  }

  test("the title of the groups file comes first, then the item's, then none", () => {
    expect(of("STORE")).toEqual(["Records", long])
    expect(of("INDEX")).toEqual(["Lookups", null])
    expect(of("CACHE")).toEqual(["Answer twice asked things at once", null])
    expect(of("BARE")).toEqual([null, null])
  })

  test("an alias shows the title of the phase it stands for", () => {
    expect(phases.map((p) => p.name)).not.toContain("OLD-STORE")
    const old = items.find((i) => i.id === "OLD-STORE")!
    expect(plainTitle(file, old)).toBe("Records")
  })

  test("search finds the item of a phase by the plain title too", () => {
    const plain = (i: (typeof items)[number]) => plainTitle(file, i)
    expect(search(items, "records", null, plain).map((i) => i.id)).toEqual(["OLD-STORE", "STORE"])
    expect(chosen(items, "records", { query: "rec", results: [] }, 0, null, plain)?.id).toBe("OLD-STORE")
  })
})
