/** Invented data for the browser tests. */
type State = "open" | "claimed" | "in_review" | "done" | "cancelled"

export interface FixtureItem {
  project: string
  id: string
  key: string
  title: string
  state: State
  track: string | null
  priority: number
  depends_on: string[]
  [extra: string]: unknown
}

export function item(
  project: string,
  id: string,
  state: State,
  track: string | null,
  deps: string[] = [],
  extra: Record<string, unknown> = {},
): FixtureItem {
  return {
    project,
    id,
    key: `${project}:${id}`,
    title: `${id.toLowerCase().replaceAll("-", " ")} task`,
    state,
    track,
    priority: 3,
    depends_on: deps.map((d) => (d.includes(":") ? d : `${project}:${d}`)),
    updated_at: "2030-01-02T10:00:00Z",
    created_at: "2030-01-01T10:00:00Z",
    ...extra,
  }
}

export function plan(items: FixtureItem[] = defaultItems(), extra: Record<string, unknown> = {}) {
  return { generated: new Date().toISOString(), keeper_read_at: new Date().toISOString(), head_seq: 41, items, fleet: { hosts: [] }, ...extra }
}

/** What makes an item of the owner one that waits for the owner. */
export const asked = {
  waits_on_operator: true,
  choices: { options: [{ id: "yes", label: "Yes", consequence: "It is done." }, { id: "no", label: "No", consequence: "It stays." }] },
}

export function defaultItems(): FixtureItem[] {
  return [
    item("alpha", "SCREEN-1", "done", "SCREENS"),
    item("alpha", "SCREEN-2", "open", "SCREENS", ["SCREEN-1", "LOCK-1"], { priority: 8 }),
    item("alpha", "LOCK-1", "in_review", "LOCKS", ["STORE-1"]),
    item("alpha", "STORE-1", "done", "STORE"),
    item("alpha", "STORE-2", "open", null, ["STORE-1"], asked),
    item("field-notes", "NOTE-1", "open", "NOTES", ["alpha:STORE-1"]),
    item("paper-trail", "PAPER-1", "done", "PAPER"),
  ]
}

/** A project of four groups: phases with inner and outer dependencies. */
export function harbourItems(): FixtureItem[] {
  const p = "harbour"
  return [
    item(p, "STORE-1", "done", "STORE"),
    item(p, "STORE-2", "open", "STORE", ["STORE-1"]),
    item(p, "INDEX-1", "open", "INDEX", ["STORE-1"]),
    item(p, "INDEX-2", "claimed", "INDEX", ["INDEX-1"]),
    item(p, "CACHE-1", "open", "CACHE"),
    item(p, "SCREEN-1", "open", "SCREENS", ["STORE-1", "INDEX-1"], { priority: 8, ...asked }),
    item(p, "SCREEN-2", "open", "SCREENS", ["SCREEN-1"]),
    item(p, "THEME-1", "done", "THEME"),
    item(p, "PHONE-1", "in_review", "PHONE", ["SCREEN-1", "THEME-1"]),
    item(p, "LOCK-1", "open", "LOCKS", ["STORE-2"]),
    item(p, "AUDIT-1", "done", "AUDIT"),
    item(p, "LOOSE-1", "done", null),
    item("field-notes", "NOTE-1", "open", "NOTES", ["harbour:STORE-1"]),
  ]
}

export const harbourGroups = {
  schema: 1,
  groups: [
    { id: "data", name: "Data", order: 1 },
    { id: "interface", name: "Interface", order: 2 },
    { id: "safety", name: "Safety", order: 3 },
  ],
  phases: [
    ...["STORE", "INDEX", "CACHE"].map((phase) => ({ project: "harbour", phase, group: "data" })),
    ...["SCREENS", "THEME", "PHONE"].map((phase) => ({ project: "harbour", phase, group: "interface" })),
    ...["LOCKS", "AUDIT"].map((phase) => ({ project: "harbour", phase, group: "safety" })),
  ],
  items: [],
  projects: [],
}

/** The time `s` seconds ago as the publishers of the page's files write it: in whole seconds. */
export const stamp = (s: number) => new Date(Date.now() - s * 1000).toISOString().replace(/\.\d{3}Z$/, "Z")

/** A row as `plangraph pull-requests` writes it: every field, null where there is nothing. */
export const pullRow = (number: number, over: Record<string, unknown> = {}) => ({
  number,
  title: "Add the frame",
  url: `https://github.com/owner/plan/pull/${number}`,
  author: "example-author",
  items: [] as string[],
  head: "0123456789abcdef0123456789abcdef01234567",
  base: "main",
  opened_at: stamp(3600),
  updated_at: stamp(600),
  mergeable: true,
  labels: [] as string[],
  review_decision: null,
  waits_for: "draft",
  detail: null,
  queue_position: null,
  ...over,
})

/** The whole file of that command. */
export const pullsFile = (pull_requests: unknown[], over: Record<string, unknown> = {}) => ({
  schema: 1,
  generated_at: stamp(90),
  repository: "owner/plan",
  last_good_at: stamp(90),
  error: null,
  warnings: [] as unknown[],
  pull_requests,
  ...over,
})

/** Groups whose phases depend on one another in a row, so that each open group needs the worker. */
export function chained(ids: string[], phases: number, each = 1) {
  const items = ids.flatMap((_, g) =>
    Array.from({ length: phases }, (_, p) =>
      Array.from({ length: each }, (_, i) =>
        item("harbour", `G${g}P${p}-${i}`, "open", `G${g}P${p}`, i ? [`G${g}P${p}-${i - 1}`] : p ? [`G${g}P${p - 1}-0`] : []),
      ),
    ).flat(),
  )
  const table = {
    schema: 1,
    groups: ids.map((id, g) => ({ id, name: `Group number ${g}`, order: g + 1 })),
    phases: ids.flatMap((group, g) => Array.from({ length: phases }, (_, p) => ({ project: "harbour", phase: `G${g}P${p}`, group }))),
  }
  return { "plan.json": plan(items), "groups.json": table }
}

/** A group of two linked unfinished phases and so many finished ones that, opened, they reach below the view. */
export function manyFinished() {
  const done = Array.from({ length: 20 }, (_, i) => `F${i}`)
  const items = [
    item("harbour", "U-1", "open", "U"),
    item("harbour", "V-1", "open", "V", ["U-1"]),
    item("harbour", "NEXT-1", "open", "NEXT", ["U-1"]),
    ...done.map((phase) => item("harbour", `${phase}-1`, "done", phase)),
  ]
  const phases = [...["U", "V", ...done].map((phase) => ({ project: "harbour", phase, group: "g" })), { project: "harbour", phase: "NEXT", group: "h" }]
  return {
    "plan.json": plan(items),
    "groups.json": { schema: 1, groups: [{ id: "g", name: "G" }, { id: "h", name: "H" }], phases },
  }
}

/** A group far taller than the view once it is open, and group `h` below it: the fourth of three columns. */
export function tallAbove() {
  const many = Array.from({ length: 36 }, (_, i) => `F${i}`)
  const groups = ["g", "a", "b", "h", "c", "d", "e"]
  const places: [string, string][] = [
    ...many.map((phase): [string, string] => [phase, "g"]),
    ["NEXT", "h"],
    ["LAST", "h"],
    ...["a", "b", "c", "d", "e"].map((id): [string, string] => [id.toUpperCase(), id]),
  ]
  // A link in each of the two groups, so that their layout takes the worker.
  const after: Record<string, string> = { F1: "F0-1", LAST: "NEXT-1" }
  const items = places.map(([phase]) => item("harbour", `${phase}-1`, "open", phase, after[phase] ? [after[phase]] : []))
  return {
    "plan.json": plan([...items, item("harbour", "NEXT-2", "open", "NEXT")]),
    "groups.json": {
      schema: 1,
      groups: groups.map((id, order) => ({ id, name: id.toUpperCase(), order })),
      phases: places.map(([phase, group]) => ({ project: "harbour", phase, group })),
    },
  }
}
