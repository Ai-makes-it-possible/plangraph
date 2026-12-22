import { describe, expect, test } from "vitest"
import { hrefOf, parseHash, type Route } from "./route"

const project = (over: Partial<Extract<Route, { page: "project" }>> = {}): Route => ({
  page: "project",
  project: "alpha",
  open: [],
  phase: null,
  item: null,
  graph: false,
  ...over,
})

describe("hash addresses", () => {
  test("pages", () => {
    expect(parseHash("")).toEqual({ page: "projects" })
    expect(parseHash("#/")).toEqual({ page: "projects" })
    expect(parseHash("#/now")).toEqual({ page: "now" })
    expect(parseHash("#/pulls")).toEqual({ page: "pulls" })
    expect(parseHash("#/nothing")).toEqual({ page: "projects" })
    expect(parseHash("#/project/")).toEqual({ page: "projects" })
  })

  test("a project address holds open groups, phase, item and the graph switch", () => {
    const route = project({ open: ["ui", "a,b&c"], phase: "T0 / next?", item: "X-1", graph: true })
    expect(parseHash(hrefOf(route))).toEqual(route)
    expect(parseHash(hrefOf(project()))).toEqual(project())
  })

  test("the old selection address opens an item", () => {
    expect(parseHash("#sel=alpha:X-1")).toEqual({ page: "item", key: "alpha:X-1" })
    expect(parseHash("#sel=alpha%3AX-1")).toEqual({ page: "item", key: "alpha:X-1" })
    expect(parseHash(hrefOf({ page: "item", key: "alpha:X 1" }))).toEqual({ page: "item", key: "alpha:X 1" })
  })

  test("a broken escape does not throw", () => {
    expect(parseHash("#/project/%E0%A4%A")).toEqual(project({ project: "%E0%A4%A" }))
  })
})
