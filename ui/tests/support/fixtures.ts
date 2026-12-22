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
  return { generated: new Date().toISOString(), head_seq: 41, items, fleet: { hosts: [] }, ...extra }
}

export function defaultItems(): FixtureItem[] {
  return [
    item("alpha", "SCREEN-1", "done", "SCREENS"),
    item("alpha", "SCREEN-2", "open", "SCREENS", ["SCREEN-1", "LOCK-1"], { priority: 8 }),
    item("alpha", "LOCK-1", "in_review", "LOCKS", ["STORE-1"]),
    item("alpha", "STORE-1", "done", "STORE"),
    item("alpha", "STORE-2", "open", null, ["STORE-1"], { waits_on_operator: true }),
    item("field-notes", "NOTE-1", "open", "NOTES", ["alpha:STORE-1"]),
    item("paper-trail", "PAPER-1", "done", "PAPER"),
  ]
}
