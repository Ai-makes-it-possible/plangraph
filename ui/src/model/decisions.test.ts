import { expect, test } from "vitest"
import { readPlan } from "@/data/plan"
import { decisionsOf, decisionTime, matchingDecisions } from "./decisions"

test("published decisions link across projects and filter only by recorded attribution", () => {
  const plan = readPlan({
    items: [
      { key: "orchard:PEAR", project: "orchard", state: "done", evidence: [
        { kind: "decision", at: "2030-04-03", ref: { id: "D-2", attribute: "agent" } },
        { kind: "decision", at: "2030-04-02", ref: { id: "D-2" } },
      ] },
      { key: "garden:BEDS", project: "garden", state: "done", answer: { text: "Yes", decision_id: "D-2" } },
    ],
    decision_text: { "D-2": "Owner confirmed the beds.", "D-8": "Text alone" },
    decisions: [{ id: "D-3", attribute: "agent", actor: "Fixture", timestamp: "2030-04-04T14:00:00Z", items: ["garden:BEDS", "orchard:HIDDEN"] }],
  })
  const rows = decisionsOf(plan)
  expect(rows.map(({ id }) => id)).toEqual(["D-8", "D-3", "D-2"])
  const shared = rows[2]!
  expect(shared.items.map(({ key }) => key)).toEqual(["orchard:PEAR", "garden:BEDS"])
  expect(shared.record).toBeNull()
  expect(decisionTime(shared)).toEqual({ at: "2030-04-02", fromEvidence: true })
  expect(matchingDecisions(rows, { project: "garden", by: "unknown", search: "BEDS", through: "2030-04-02" })).toEqual([shared])
  expect(matchingDecisions(rows, { from: "2030-04-03" }).map(({ id }) => id)).toEqual(["D-3"])
  expect(matchingDecisions(rows, { by: "agent" })[0]!.items.map(({ key }) => key)).toEqual(["garden:BEDS"])
})
