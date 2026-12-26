import { describe, expect, test } from "vitest"
import { readPlan } from "@/data/plan"
import { agentBrief, dependenciesOf, evidenceRows, indexItems, waitsFor } from "./details"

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
    item("alpha", "C", "open", ["alpha:A", "alpha:B", "alpha:B", "alpha:GONE"], { waits_on_operator: true, choices: { options: [{ id: "a", label: "A" }, { id: "b", label: "B" }] } }),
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

  test("commits and pull requests are linked only where the evidence names the repository", () => {
    const rows = evidenceRows(with_!.evidence)
    expect(rows[0]!.parts).toEqual([{ text: "commit 0123456", href: `https://github.com/someone/tool/commit/${sha}` }])
    expect(rows[1]!.parts).toEqual([{ text: "commit 0123456" }])
    expect(rows[2]!.parts).toEqual([{ text: "pull request #7" }, { text: "decision D-12" }])
    expect(rows[3]!.parts).toEqual([{ text: "on h1" }])
    expect(rows[4]!.parts).toEqual([])
    expect(rows[5]!.parts).toEqual([])
  })

  test("a deployment names the hosts it reached and the revisions it landed", () => {
    const [deploy] = readPlan({
      items: [item("alpha", "D", "done", [], { evidence: [{ kind: "deploy", ref: { hosts: { h1: sha, h2: null }, landings: [sha] } }] })],
    }).items
    expect(evidenceRows(deploy!.evidence)[0]!.parts).toEqual([{ text: "landed 0123456" }, { text: "on h1 at 0123456" }, { text: "on h2" }])
  })
})

test("a rule is in force and not waited for", () => {
  const rows = readPlan({
    items: [item("alpha", "RULE-1", "open", [], { kind: "decision" }), item("alpha", "X", "open", ["alpha:RULE-1", "alpha:Y"]), item("alpha", "Y", "open")],
  }).items
  const all = indexItems(rows)
  expect(waitsFor(all.byKey.get("alpha:X")!, all).on.map((d) => d.key)).toEqual(["alpha:Y"])
})

test("a cancelled dependency is not waited for; it and one outside the plan stay dependencies", () => {
  const rows = readPlan({
    items: [item("alpha", "X", "open", ["alpha:OFF", "alpha:GONE"]), item("alpha", "OFF", "cancelled"), item("alpha", "Y", "open", ["alpha:OFF"])],
  }).items
  const all = indexItems(rows)
  const x = all.byKey.get("alpha:X")!
  expect(waitsFor(x, all).on.map((d) => d.key)).toEqual(["alpha:GONE"])
  expect(waitsFor(all.byKey.get("alpha:Y")!, all).on).toEqual([])
  expect(dependenciesOf(x, all).map((d) => d.key)).toEqual(["alpha:OFF", "alpha:GONE"])
})

test("only a cancelled item shows the reason from its latest cancellation", () => {
  const plan = readPlan({
    items: [item("alpha", "OFF", "cancelled"), item("alpha", "OPEN", "open"), item("alpha", "OLD", "cancelled")],
    activity: [
      { type: "cancelled", key: "alpha:OFF", reason: "A superseded reason" },
      { type: "cancelled", key: "alpha:OPEN", reason: "It reopened" },
      { type: "cancelled", key: "alpha:OFF", reason: "The experiment ended" },
      { type: "cancelled", key: "alpha:OLD", reason: { nested: "hidden" } },
    ],
  })
  expect(plan.items.map((row) => row.cancelReason)).toEqual(["The experiment ended", null, null])
})

test("the agent brief uses published work, state and links and caps a long Unicode description", () => {
  const [task, dep] = readPlan({ items: [
    item("alpha", "TASK", "open", ["alpha:OLDER", "alpha:MISSING"], {
      title: "Draw the plans", description: "Why: It clarifies the site.\nHow: Sketch the orchard.",
      done_criteria: "A drawing is ready", choices: { refs: ["doc:docs/plans.md"] },
      evidence: [{ kind: "commit", ref: { sha: "0123456", repo: "someone/tool" } }],
    }),
    item("alpha", "OLDER", "done"),
  ] }).items
  const index = indexItems([task!, dep!])
  const brief = agentBrief(task!, index)
  expect(brief).toContain("alpha:TASK — Draw the plans")
  expect(brief).toContain("Why: It clarifies the site.\nHow: Sketch the orchard.")
  expect(brief).toContain("Done when: A drawing is ready")
  expect(brief).toContain("alpha:OLDER (Done)")
  expect(brief).toContain("alpha:MISSING (state not known)")
  expect(brief).toContain("doc:docs/plans.md")
  expect(brief).toContain("https://github.com/someone/tool/commit/0123456")
  const capped = agentBrief({
    ...task!,
    description: "🌱".repeat(5000),
    designRef: "doc:docs/orchard.md",
  }, index)
  expect(capped.length).toBeLessThanOrEqual(4000)
  expect(capped).toMatch(/\[Brief truncated\]$/)
  expect(capped).not.toMatch(/[\uD800-\uDFFF]/u)
  expect(capped).toContain("🌱")
  expect(capped).toContain("Done when: A drawing is ready")
  expect(capped).toContain("alpha:OLDER (Done)")
  expect(capped).toContain("alpha:MISSING (state not known)")
  expect(capped).toContain("doc:docs/orchard.md")
  expect(capped).toContain("https://github.com/someone/tool/commit/0123456")

  const largeFields = agentBrief({ ...task!, title: "t".repeat(5000), doneCriteria: "d".repeat(5000) }, index)
  expect(largeFields.length).toBeLessThanOrEqual(4000)
  expect(largeFields).toMatch(/\[Brief truncated\]$/)
  expect(largeFields).toContain("alpha:TASK — t")
  expect(largeFields).toContain("Done when: d")
  expect(largeFields).toContain("alpha:OLDER (Done)")
  expect(largeFields).toContain("doc:docs/plans.md")
})
