import { describe, expect, test } from "vitest"
import { readPlan } from "@/data/plan"
import { readPulls } from "@/data/pulls"
import { dependenciesOf, evidenceRows, indexItems, repositoryOf, waitsFor } from "./details"

const item = (project: string, id: string, state: string, deps: string[] = [], extra = {}) => ({
  project,
  id,
  key: `${project}:${id}`,
  state,
  depends_on: deps,
  ...extra,
})

const items = readPlan({
  items: [
    item("alpha", "A", "done"),
    item("alpha", "B", "open"),
    item("alpha", "C", "open", ["alpha:A", "alpha:B", "alpha:B", "alpha:GONE"], { waits_on_operator: true }),
    item("field-notes", "N", "claimed", ["alpha:C"]),
  ],
}).items
const index = indexItems(items)

describe("UI-FLOW-CONNECTIONS: what blocks an item and what waits for it", () => {
  test("dependencies are listed once, unknown ones kept", () => {
    expect(dependenciesOf(index.byKey.get("alpha:C")!, index)).toEqual([
      { key: "alpha:A", item: index.byKey.get("alpha:A") },
      { key: "alpha:B", item: index.byKey.get("alpha:B") },
      { key: "alpha:GONE", item: undefined },
    ])
  })

  test("only unfinished dependencies and the owner are waited for, and nothing once done", () => {
    const c = index.byKey.get("alpha:C")!
    expect(waitsFor(c, index)).toEqual({ on: dependenciesOf(c, index).slice(1), owner: true })
    expect(waitsFor({ ...c, state: "done" }, index)).toEqual({ on: [], owner: false })
  })

  test("dependents are found over projects", () => {
    expect(index.dependents.get("alpha:C")?.map((i) => i.key)).toEqual(["field-notes:N"])
    expect(index.dependents.get("alpha:B")?.map((i) => i.key)).toEqual(["alpha:C"])
  })
})

describe("evidence", () => {
  const sha = "0123456789abcdef0123456789abcdef01234567"
  const [with_] = readPlan({
    items: [
      item("alpha", "E", "done", [], {
        evidence: [
          { kind: "commit", ref: { sha, repo: "someone/tool" }, at: "2030-01-02T00:00:00Z", verified: true },
          { kind: "commit+ci", ref: { commit: sha } },
          { kind: "decision", ref: { id: "D-12", prs: [{ pr: 7 }, { pr: 7 }] } },
          { kind: "deploy", ref: { host: "h1", id: "x" } },
          { kind: "commit", ref: { sha: "javascript:alert(1)", repo: "../x" } },
          { kind: "note", ref: { anything: { nested: true } } },
        ],
      }),
    ],
  }).items

  test("commits and pull requests are linked when the repository is known", () => {
    const rows = evidenceRows(with_!.evidence, "owner/plan")
    expect(rows[0]!.parts).toEqual([{ text: "commit 0123456", href: `https://github.com/someone/tool/commit/${sha}` }])
    expect(rows[1]!.parts).toEqual([{ text: "commit 0123456", href: `https://github.com/owner/plan/commit/${sha}` }])
    expect(rows[2]!.parts).toEqual([
      { text: "pull request #7", href: "https://github.com/owner/plan/pull/7" },
      { text: "decision D-12" },
    ])
    expect(rows[3]!.parts).toEqual([{ text: "on h1" }])
  })

  test("without a repository, or with a value that is no commit, there is no link", () => {
    const rows = evidenceRows(with_!.evidence, null)
    expect(rows[1]!.parts).toEqual([{ text: "commit 0123456" }])
    expect(rows[4]!.parts).toEqual([])
    expect(rows[5]!.parts).toEqual([])
    expect(evidenceRows(with_!.evidence, "https://elsewhere.example/x")[1]!.parts).toEqual([{ text: "commit 0123456" }])
  })

  test("the pull request list names the repository of the projects in it", () => {
    const pulls = readPulls({ schema: 1, repository: "owner/plan", pull_requests: [{ number: 1, items: ["alpha:E"] }] })
    expect(repositoryOf("alpha", pulls)).toBe("owner/plan")
    expect(repositoryOf("field-notes", pulls)).toBeNull()
    expect(repositoryOf("alpha", null)).toBeNull()
  })
})
