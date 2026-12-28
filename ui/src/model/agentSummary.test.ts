import { expect, test } from "vitest"
import { agentSummary, type AgentGroup } from "./agentSummary"
import { readAgents } from "@/data/agents"
import { indexItems } from "./details"
import { hostCards } from "./now"

test.each([
  ["implement", "writer"], ["writer", "writer"], ["fix", "writer"],
  ["review", "reviewer"], ["reviewer", "reviewer"], ["judge", "reviewer"], ["research", "reviewer"],
  ["test", "tester"], ["tester", "tester"], ["check", "tester"],
  ["build", "builder"], ["builder", "builder"],
  ["coordinate", "coordinator"], ["coordinator", "coordinator"], ["orchestrate", "coordinator"], ["drive", "coordinator"],
  ["unlisted-role", "not known"],
])("counts a published %s role as %s", (role, label) => {
  const file = readAgents({ hosts: [{ host: "Sample", readable: true, agents: [{ role }] }] })
  const runs = hostCards(file, [], indexItems([]))[0]!.runs
  expect(agentSummary(runs, "all")[0]?.counts).toEqual([{ label, count: 1 }])
})

test("four provider rows persist and every grouping counts each agent once", () => {
  const file = readAgents({ hosts: [{ host: "Sample", readable: true, agents: [
    { name: "writer-looking-name", runtime: "claude", project: "paper" },
    { runtime: "codex", role: "implement", project: "paper" },
    { runtime: "codex", role: "test", wait: "build", project: "ink" },
    { runtime: "new", role: "review", quiet: true, wait: "tests" },
  ] }] })
  const runs = hostCards(file, [], indexItems([]))[0]!.runs
  for (const group of ["provider", "project", "type", "all"] as AgentGroup[]) {
    expect(agentSummary(runs, group).flatMap(({ counts }) => counts).reduce((n, count) => n + count.count, 0)).toBe(4)
  }
  expect(agentSummary([], "provider").map(({ name, counts }) => [name, counts.length])).toEqual([
    ["claude", 0], ["codex", 0], ["agy", 0], ["opencode", 0],
  ])
  const rows = agentSummary(runs, "provider")
  expect(rows.map(({ name }) => name)).toEqual(["claude", "codex", "agy", "opencode", "new"])
  expect(rows[0]?.counts[0]?.label).toBe("not known")
  expect(rows[1]?.counts.map(({ label }) => label)).toEqual(["writer", "waiting"])
  expect(rows[4]?.counts.map(({ label }) => label)).toEqual(["silent"])
})
