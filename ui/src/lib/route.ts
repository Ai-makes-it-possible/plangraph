import { useEffect, useSyncExternalStore } from "react"

export type ProjectRoute = {
  page: "project"
  project: string
  /** Ids of the opened groups. */
  open: string[]
  /** Ids of the groups whose finished phases are shown; absent for none. */
  unfolded?: string[]
  phase: string | null
  /** Id of the marked item within the project. */
  item: string | null
  /** The items of the phase are shown as a graph, not as a list. */
  graph: boolean
  wishes?: boolean
}

export type DecisionFilters = {
  project?: string
  by?: "human" | "agent" | "unknown"
  from?: string
  through?: string
  search?: string
}

export type DecisionsRoute = { page: "decisions"; id: string | null; filters?: DecisionFilters }

export type Route =
  | { page: "projects" }
  | { page: "now" }
  | { page: "pulls" }
  | { page: "settings" }
  | { page: "telemetry" }
  | DecisionsRoute
  /** The list of what waits for the owner or of the past, or one of them by its key. */
  | { page: "questions"; key: string | null; history?: boolean }
  /** The old page's `#sel=<key>` address. */
  | { page: "item"; key: string }
  | ProjectRoute

function decode(part: string) {
  try {
    return decodeURIComponent(part)
  } catch {
    return part
  }
}

/** The old page's tabs that have a page of their own now; all others are under Projects. */
const OLD_TABS: Record<string, "now" | "pulls"> = {
  agents: "now",
  hosts: "now",
  pulls: "pulls",
  "pull-requests": "pulls",
  deployments: "pulls",
}

/** A value of an old address; a broken one counts as absent. */
function oldValue(raw = "") {
  try {
    return decodeURIComponent(raw)
  } catch {
    return ""
  }
}

/** A `sel` names an item where a project and an id stand in it. */
const isKey = (key: string) => /^[^:]+:[^]*[^:\s]/.test(key)

/** An address the old page wrote (its `page_store.js`): the item, else the project, else the tab's page. */
function parseOld(text: string): Route {
  const fields = new Map<string, string>()
  for (const pair of text.split("&")) {
    const at = pair.indexOf("=")
    if (at <= 0) continue
    const [name, value] = [pair.slice(0, at), pair.slice(at + 1)]
    // A broken `sel` is no field at all, so that it hides no good one.
    if (name !== "sel" || isKey(oldValue(value))) fields.set(name, value)
  }
  const key = oldValue(fields.get("sel"))
  if (key) return { page: "item", key }
  const tab = oldValue(fields.get("pg"))
  if (tab === "decisions") return { page: "decisions", id: null }
  // Which boxes were open says something only about the graph and the table.
  const drawn = tab === "" || tab === "graph" || tab === "table"
  const only = (name: string) => {
    const values = (fields.get(name) ?? "").split(",").map(oldValue).filter(Boolean)
    const projects = new Set(values.map((value) => value.split("|")[0]!))
    return projects.size === 1 ? [...projects][0]! : ""
  }
  const project = oldValue(fields.get("fp")) || only("fpr") || (drawn && (only("op") || only("oph")))
  if (project) return projectRoute(project)
  return { page: Object.hasOwn(OLD_TABS, tab) ? OLD_TABS[tab]! : "projects" }
}

/** Read durable page, selection and filter state from the hash. */
export function parseHash(hash: string): Route {
  const text = hash.replace(/^#/, "")
  if (!text.startsWith("/")) return parseOld(text)
  const [path = "", query = ""] = text.replace(/^\//, "").split(/\?(.*)/s)
  const [head, ...rest] = path.split("/")
  if (head === "now") return { page: "now" }
  if (head === "pulls") return { page: "pulls" }
  if (head === "telemetry") return { page: "telemetry" }
  if (head === "settings") return { page: "settings" }
  const project = rest.join("/")
  // A key holds a colon, so no key reads "history".
  if (head === "questions") return project === "history" ? { page: "questions", key: null, history: true } : { page: "questions", key: project ? decode(project) : null }
  if (head === "decisions") {
    const params = new URLSearchParams(query)
    const by = params.get("by")
    const filters: DecisionFilters = {
      project: params.get("project") || undefined,
      by: by === "human" || by === "agent" || by === "unknown" ? by : undefined,
      from: params.get("from") || undefined,
      through: params.get("through") || undefined,
      search: params.get("q") || undefined,
    }
    return { page: "decisions", id: project ? decode(project) : null, ...(Object.values(filters).some(Boolean) && { filters }) }
  }
  if (head !== "project" || !project) return { page: "projects" }
  // Split before decoding, so that an encoded separator stays part of its value.
  const params = new Map(
    query
      .split("&")
      .filter(Boolean)
      .map((pair) => {
        const at = pair.indexOf("=")
        return at < 0 ? [pair, ""] : [pair.slice(0, at), pair.slice(at + 1)]
      }),
  )
  const value = (name: string) => {
    const raw = params.get(name)
    return raw ? decode(raw) : null
  }
  const listed = (name: string) => (params.get(name) ?? "").split(",").filter(Boolean).map(decode)
  const unfolded = listed("done")
  return {
    page: "project",
    project: decode(project),
    open: listed("open"),
    ...(unfolded.length && { unfolded }),
    // An empty phase is the name of the box of the unsorted.
    phase: params.has("phase") ? decode(params.get("phase")!) : null,
    item: value("item"),
    graph: params.get("view") === "graph",
    ...(params.get("wishes") === "1" && { wishes: true }),
  }
}

/** Write a shareable address for a page and its current selection. */
export function hrefOf(route: Route): string {
  if (route.page === "projects") return "#/"
  if (route.page === "now") return "#/now"
  if (route.page === "pulls") return "#/pulls"
  if (route.page === "telemetry") return "#/telemetry"
  if (route.page === "settings") return "#/settings"
  if (route.page === "item") return `#sel=${encodeURIComponent(route.key)}`
  const e = encodeURIComponent
  if (route.page === "decisions") {
    const { project, by, from, through, search } = route.filters ?? {}
    const params = new URLSearchParams()
    for (const [key, value] of Object.entries({ project, by, from, through, q: search })) {
      if (value) params.set(key, value)
    }
    const suffix = params.toString()
    return `#/decisions${route.id ? `/${e(route.id)}` : ""}${suffix ? `?${suffix}` : ""}`
  }
  // A colon is part of every key and needs no escape here.
  if (route.page === "questions") {
    if (route.key === null) return route.history ? "#/questions/history" : "#/questions"
    return `#/questions/${e(route.key).replace(/%3A/g, ":")}`
  }
  const query = [
    route.open.length ? `open=${route.open.map(e).join(",")}` : "",
    route.unfolded?.length ? `done=${route.unfolded.map(e).join(",")}` : "",
    route.phase !== null ? `phase=${e(route.phase)}` : "",
    route.item !== null ? `item=${e(route.item)}` : "",
    route.graph ? "view=graph" : "",
    route.wishes ? "wishes=1" : "",
  ].filter(Boolean)
  return `#/project/${e(route.project)}${query.length ? `?${query.join("&")}` : ""}`
}

export function projectRoute(project: string, over: Partial<ProjectRoute> = {}): ProjectRoute {
  return { page: "project", project, open: [], phase: null, item: null, graph: false, ...over }
}

/** Adds a history entry, so that Back returns. */
export function navigate(route: Route) {
  const href = hrefOf(route)
  if (href !== location.hash) location.hash = href
}

/** Changes the address without a history entry. */
export function redirect(route: Route) {
  history.replaceState(history.state, "", hrefOf(route))
  dispatchEvent(new HashChangeEvent("hashchange"))
}

const STEP = "plangraph:step"

/**
 * Tells a step to a new history entry from Back and Forward, by a mark on every entry seen.
 * `popstate` comes in every browser, and for a step before the code that made it goes on.
 */
function markSteps() {
  const mark = () => history.replaceState({ seen: true }, "")
  const arrived = () => {
    const back = history.state?.seen === true
    if (!back) mark()
    dispatchEvent(new CustomEvent(STEP, { detail: back }))
  }
  mark()
  addEventListener("popstate", arrived)
  return () => removeEventListener("popstate", arrived)
}

/** Calls `step` when the address moves in the history: with true for Back and Forward. */
export function onStep(step: (back: boolean) => void) {
  const heard = (event: Event) => step((event as CustomEvent<boolean>).detail)
  addEventListener(STEP, heard)
  return () => removeEventListener(STEP, heard)
}

function subscribe(changed: () => void) {
  addEventListener("hashchange", changed)
  return () => removeEventListener("hashchange", changed)
}

/** Replaces an old page's address by its new form, without a history entry. */
export function replaceOld(hash: string) {
  const text = hash.replace(/^#/, "")
  if (!text || text.startsWith("/")) return
  const route = parseOld(text)
  // An item's address becomes its project address once the plan says where the item stands.
  if (route.page !== "item") redirect(route)
}

/** A query holding one of these is an address of the old page; `v` only with one of its values. */
const OLD_QUERY = /(^|&)((sel|q|pg|gc|sb|so|cph|cpr|op|oph|ex|fp|fpr|fph|fst|fow|fop|fl|em|mm)=|v=(table|graph)(&|$)|[tna]_\w+=)/

/** The old page also kept its fields in the query; they move behind the `#`, where fields there win. */
export function moveOldQuery() {
  const query = location.search.slice(1)
  if (!OLD_QUERY.test(query)) return
  // A new address says all there is; the old query beside it is dropped.
  const hash = location.hash.startsWith("#/") ? location.hash : `#${[query, location.hash.slice(1)].filter(Boolean).join("&")}`
  history.replaceState(history.state, "", `${location.pathname}${hash}`)
  dispatchEvent(new HashChangeEvent("hashchange"))
}

/** Read the current address without installing any navigation observers. */
export const useHashValue = () => useSyncExternalStore(subscribe, () => location.hash)

export function useHash(): string {
  const hash = useHashValue()
  useEffect(markSteps, [])
  useEffect(moveOldQuery, [])
  // Read anew: the step above may have changed the address since `hash` was read.
  useEffect(() => replaceOld(location.hash), [hash])
  return hash
}
