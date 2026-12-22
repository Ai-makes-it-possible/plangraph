import { useSyncExternalStore } from "react"

export type ProjectRoute = {
  page: "project"
  project: string
  /** Ids of the opened groups. */
  open: string[]
  phase: string | null
  /** Id of the marked item within the project. */
  item: string | null
  /** The items of the phase are shown as a graph, not as a list. */
  graph: boolean
}

export type Route =
  | { page: "projects" }
  | { page: "now" }
  | { page: "pulls" }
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

export function parseHash(hash: string): Route {
  const text = hash.replace(/^#/, "")
  if (!text.startsWith("/")) {
    const old = text.split("&").find((field) => field.startsWith("sel="))
    if (old && old.length > 4) return { page: "item", key: decode(old.slice(4)) }
  }
  const [path = "", query = ""] = text.replace(/^\//, "").split(/\?(.*)/s)
  const [head, ...rest] = path.split("/")
  if (head === "now") return { page: "now" }
  if (head === "pulls") return { page: "pulls" }
  const project = rest.join("/")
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
  return {
    page: "project",
    project: decode(project),
    open: (params.get("open") ?? "").split(",").filter(Boolean).map(decode),
    // An empty phase is the name of the box of the unsorted.
    phase: params.has("phase") ? decode(params.get("phase")!) : null,
    item: value("item"),
    graph: params.get("view") === "graph",
  }
}

export function hrefOf(route: Route): string {
  if (route.page === "projects") return "#/"
  if (route.page === "now") return "#/now"
  if (route.page === "pulls") return "#/pulls"
  if (route.page === "item") return `#sel=${encodeURIComponent(route.key)}`
  const e = encodeURIComponent
  const query = [
    route.open.length ? `open=${route.open.map(e).join(",")}` : "",
    route.phase !== null ? `phase=${e(route.phase)}` : "",
    route.item !== null ? `item=${e(route.item)}` : "",
    route.graph ? "view=graph" : "",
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

function subscribe(changed: () => void) {
  addEventListener("hashchange", changed)
  return () => removeEventListener("hashchange", changed)
}

export function useHash(): string {
  return useSyncExternalStore(subscribe, () => location.hash)
}
