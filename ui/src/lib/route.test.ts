import { afterEach, describe, expect, test, vi } from "vitest"
import { hrefOf, moveOldQuery, parseHash, replaceOld, type Route } from "./route"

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
  test("decision identity and filters round-trip without confusing a project with a path", () => {
    const route = { page: "decisions", id: "D-17", filters: { project: "a & b", by: "human", from: "2030-01-03", through: "2030-02-01", search: "x/y?#" } } as const
    expect(parseHash(hrefOf(route))).toEqual(route)
    expect(parseHash("#/decisions")).toEqual({ page: "decisions", id: null })
    expect(parseHash("#pg=decisions")).toEqual({ page: "decisions", id: null })
    expect(parseHash("#/decisions?by=anything")).toEqual({ page: "decisions", id: null })
  })
  test("pages", () => {
    expect(parseHash("")).toEqual({ page: "projects" })
    expect(parseHash("#/")).toEqual({ page: "projects" })
    expect(parseHash("#/now")).toEqual({ page: "now" })
    expect(parseHash("#/pulls")).toEqual({ page: "pulls" })
    expect(parseHash("#/nothing")).toEqual({ page: "projects" })
    expect(parseHash("#/project/")).toEqual({ page: "projects" })
  })

  test("the questions and one of them", () => {
    expect(parseHash("#/questions")).toEqual({ page: "questions", key: null })
    expect(parseHash("#/questions/")).toEqual({ page: "questions", key: null })
    expect(parseHash("#/questions/alpha:Q-1")).toEqual({ page: "questions", key: "alpha:Q-1" })
    expect(parseHash("#/questions/alpha%3AQ%201")).toEqual({ page: "questions", key: "alpha:Q 1" })
    expect(hrefOf({ page: "questions", key: null })).toBe("#/questions")
    expect(hrefOf({ page: "questions", key: "alpha:Q 1/x?" })).toBe("#/questions/alpha:Q%201%2Fx%3F")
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

describe("addresses of the old page", () => {
  afterEach(() => vi.unstubAllGlobals())

  test.each([
    ["graph", "projects"],
    ["table", "projects"],
    ["needs", "projects"],
    ["qa", "projects"],
    ["activity", "projects"],
    ["progress", "projects"],
    ["knowledge", "projects"],
    ["settings", "projects"],
    ["hosts", "now"],
    ["agents", "now"],
    ["pulls", "pulls"],
    ["pull-requests", "pulls"],
    ["deployments", "pulls"],
  ])("the tab %s opens %s", (tab, page) => {
    expect(parseHash(`#gc=3&pg=${tab}`)).toEqual({ page })
  })

  test("the views without a tab name open the projects", () => {
    for (const hash of ["#v=table", "#n_sort=age", "#t_q=x", "#a_range=24h", "#sb=qa&so=1", "#q=hello&mm=hide"]) {
      expect(parseHash(hash)).toEqual({ page: "projects" })
    }
  })

  test("an item wins over project and tab, whatever stands beside it", () => {
    const hash = "#gc=3&pg=hosts&v=table&fp=beta&sel=alpha%3AX-1&q=a&fst=open&em=cross"
    expect(parseHash(hash)).toEqual({ page: "item", key: "alpha:X-1" })
  })

  test("a named project opens without an item", () => {
    for (const hash of ["#fp=alpha", "#fpr=alpha&fst=open", "#pg=agents&fpr=alpha", "#op=alpha", "#gc=3&pg=graph&oph=alpha%7Cbuild,alpha%7Ctest", "#v=table&op=alpha"]) {
      expect(parseHash(hash), hash).toEqual(project())
    }
    expect(parseHash("#fp=a%20b")).toEqual(project({ project: "a b" }))
  })

  test("several projects, or open boxes behind another tab, name none", () => {
    expect(parseHash("#fpr=alpha,beta")).toEqual({ page: "projects" })
    expect(parseHash("#op=alpha,beta")).toEqual({ page: "projects" })
    expect(parseHash("#pg=hosts&op=alpha")).toEqual({ page: "now" })
    expect(parseHash("#cpr=alpha&cph=alpha%7Cbuild&fph=build")).toEqual({ page: "projects" })
  })

  test("broken values are ignored and the rest still applies", () => {
    expect(parseHash("#sel=%ZZ&fp=alpha")).toEqual(project())
    expect(parseHash("#sel=nothing&pg=hosts")).toEqual({ page: "now" })
    expect(parseHash("#sel=&fp=%ZZ&fpr=%ZZ,alpha")).toEqual(project())
    for (const hash of ["#%%%", "#&&==&", "#pg=%ZZ", "#sel", "#=x", "#sel=alpha:", "#nonsense"]) {
      expect(parseHash(hash), hash).toEqual({ page: "projects" })
    }
  })

  test("a sel without an id is ignored, also where it would hide a good one", () => {
    for (const sel of ["alpha:%20", "alpha::", "alpha:", "alpha", "%20:%20"]) {
      expect(parseHash(`#sel=${sel}&pg=hosts`), sel).toEqual({ page: "now" })
      expect(parseHash(`#sel=alpha%3AX-1&sel=${sel}`), sel).toEqual({ page: "item", key: "alpha:X-1" })
    }
    expect(parseHash("#sel=alpha%3AX%201")).toEqual({ page: "item", key: "alpha:X 1" })
  })

  test("the address is replaced by the new form without a history entry", () => {
    const replaceState = vi.fn()
    const pushState = vi.fn()
    const dispatch = vi.fn()
    vi.stubGlobal("history", { state: null, replaceState, pushState })
    vi.stubGlobal("dispatchEvent", dispatch)
    vi.stubGlobal("HashChangeEvent", class {})
    replaceOld("#pg=hosts")
    expect(replaceState).toHaveBeenCalledWith(null, "", "#/now")
    replaceOld("#fpr=alpha")
    expect(replaceState).toHaveBeenLastCalledWith(null, "", "#/project/alpha")
    replaceOld("#nonsense")
    expect(replaceState).toHaveBeenLastCalledWith(null, "", "#/")
    expect(pushState).not.toHaveBeenCalled()
    expect(dispatch).toHaveBeenCalledTimes(3)
  })

  test("new addresses, the empty one and an item are left alone", () => {
    const replaceState = vi.fn()
    vi.stubGlobal("history", { state: null, replaceState })
    for (const hash of ["", "#", "#/", "#/now", "#/project/alpha?item=X-1", "#sel=alpha%3AX-1"]) replaceOld(hash)
    expect(replaceState).not.toHaveBeenCalled()
  })

  const at = (search: string, hash: string) => {
    const replaceState = vi.fn()
    vi.stubGlobal("location", { pathname: "/pages/", search, hash })
    vi.stubGlobal("history", { state: null, replaceState })
    vi.stubGlobal("dispatchEvent", vi.fn())
    vi.stubGlobal("HashChangeEvent", class {})
    moveOldQuery()
    return replaceState.mock.calls.map((call) => call[2])
  }

  test("the fields of an old query address move behind the #, where the old hash wins", () => {
    expect(at("?sel=alpha%3AX-1", "")).toEqual(["/pages/#sel=alpha%3AX-1"])
    expect(at("?sel=alpha:X-1&pg=hosts", "#sel=alpha:X-2")).toEqual(["/pages/#sel=alpha:X-1&pg=hosts&sel=alpha:X-2"])
    expect(parseHash("#sel=alpha:X-1&pg=hosts&sel=alpha:X-2")).toEqual({ page: "item", key: "alpha:X-2" })
  })

  test("any field of the old page in the query is opened the same way", () => {
    expect(at("?pg=hosts&sel=alpha%3AX-1", "")).toEqual(["/pages/#pg=hosts&sel=alpha%3AX-1"])
    expect(at("?pg=hosts", "")).toEqual(["/pages/#pg=hosts"])
    expect(at("?fpr=alpha", "#pg=agents")).toEqual(["/pages/#fpr=alpha&pg=agents"])
  })

  test("beside a new address the old query is dropped and the address stays", () => {
    expect(at("?sel=alpha:X-1", "#/now")).toEqual(["/pages/#/now"])
    expect(at("?pg=hosts", "#/")).toEqual(["/pages/#/"])
  })

  test("a query that is not the old page's is left alone", () => {
    expect(at("", "")).toEqual([])
    expect(at("?v=3&utm=x", "")).toEqual([])
    expect(at("?page=2", "#/now")).toEqual([])
  })
})
