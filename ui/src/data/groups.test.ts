import { describe, expect, test } from "vitest"
import { phaseKey, readGroups } from "./groups"

describe("groups.json", () => {
  test("reads groups, phase mapping, item phases and projects", () => {
    const groups = readGroups({
      schema: 1,
      groups: [{ id: "two", name: "Two", order: 2 }, { id: "one", name: "One", order: 1 }, { id: "nameless" }],
      phases: [{ project: "alpha", phase: "A", group: "one" }, { project: "alpha", phase: "B", group: "gone" }],
      items: [{ key: "alpha:X", phase: "A" }],
      projects: [{ project: "alpha", order: 1 }, { project: "field-notes", paused: "waits for the owner" }],
    })
    expect(groups.groups.map((g) => g.id)).toEqual(["one", "two"])
    expect(groups.phases.get(phaseKey("alpha", "A"))).toBe("one")
    expect(groups.phases.has(phaseKey("alpha", "B"))).toBe(false)
    expect(groups.itemPhases.get("alpha:X")).toBe("A")
    expect(groups.projects.get("alpha")).toEqual({ order: 1, name: null, hidden: false, finished: false, paused: null })
    expect(groups.projects.get("field-notes")).toMatchObject({ order: null, paused: "waits for the owner" })
  })

  test("refuses another schema and a file without groups", () => {
    expect(() => readGroups({ schema: 2, groups: [] })).toThrow()
    expect(() => readGroups({ schema: 1 })).toThrow()
  })
})
