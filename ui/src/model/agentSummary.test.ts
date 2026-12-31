import { expect, test } from "vitest"
import { agentSummary, reportedActivity, type AgentCount, type AgentGroup } from "./agentSummary"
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

test("keeps unknown and waiting coordinator activity separate in every grouping", () => {
  const work = { role: "coordinator", project: "paper", item: "paper:BUILD-1" }
  const file = readAgents({ hosts: [{ host: "Sample", readable: true, agents: [
    { ...work, name: "Sample planning coordinator", runtime: "claude", state: "running" },
    { ...work, name: "Sample web coordinator", runtime: "codex", state: "unknown", wait: "owner" },
    { ...work, name: "Sample intake coordinator", runtime: "codex", state: "waiting", wait: "next_event" },
    { ...work, name: "Sample queued coordinator", runtime: "spawner-run", model: "gpt-6.2-sol", state: "unknown", wait: "place" },
  ] }] })
  const runs = hostCards(file, [], indexItems([]))[0]!.runs
  const groups: [AgentGroup, string, AgentCount][] = [
    ["type", "coordinator", "running"], ["project", "paper", "coordinator"], ["all", "All", "coordinator"],
  ]
  for (const [group, name, active] of groups) {
    expect(agentSummary(runs, group)).toEqual([{
      name, runs, counts: [{ label: active, count: 1 }, { label: "waiting", count: 2 }, { label: "unknown activity", count: 1 }],
    }])
  }
  const [claude, codex] = agentSummary(runs, "provider")
  expect(claude).toEqual({ name: "claude", runs: runs.slice(0, 1), counts: [{ label: "coordinator", count: 1 }] })
  expect(codex).toEqual({ name: "codex", runs: runs.slice(1), counts: [{ label: "waiting", count: 2 }, { label: "unknown activity", count: 1 }] })
})

test("keeps old and silent precedence, reasonless waits, and legacy activity defaults", () => {
  const file = readAgents({ hosts: [
    { host: "Sample", readable: true, agents: [
      {}, { wait: "build" }, { state: "waiting" }, { state: "unknown" },
      { quiet: true, state: "unknown" }, { quiet: true, state: "waiting", wait: "build" },
      { quiet: true, state: "unknown", wait: "place" },
    ] },
    { host: "Retained", readable: false, agents: [
      { quiet: true, state: "waiting", wait: "build" }, { state: "unknown", wait: "place" },
    ] },
  ] })
  const runs = hostCards(file, [], indexItems([])).flatMap(({ runs }) => runs)
  expect(agentSummary(runs, "all")[0]?.counts).toEqual([
    { label: "not known", count: 1 }, { label: "waiting", count: 2 },
    { label: "silent", count: 3 }, { label: "old", count: 2 }, { label: "unknown activity", count: 1 },
  ])
})

test.each([
  ["sonnet", "claude"], ["opus", "claude"], ["haiku", "claude"], ["fable", "claude"],
  ["claude-fable-preview", "claude"], ["claude-next", "claude"],
  ["claude-sonnet-5-6", "claude"], ["anthropic/claude-haiku-5-5", "claude"],
  ["gpt-6.2-sol", "codex"], ["cx-gpt-6-luna", "codex"], ["omniroute/cx-gpt-6-luna", "codex"],
  ["gemini-4-neon", "agy"], ["gemini/gemini-3.8-flash", "agy"], ["agy/claude-sonnet-5-5", "agy"],
  ["glm-5.3-flash-free", "opencode"], ["opencode-go/muse-ember-1.1-free", "opencode"],
  ["mimo-v2.6-flash", "opencode"], ["mimo/mimo-v2.6-pro", "opencode"],
  ["kimi-k3", "opencode"], ["minimax-m3", "opencode"], ["subq-savant-1.4-free", "opencode"],
  ["beam-free", "opencode"], ["opencode-zen/deepseek-v4.1-flash", "opencode"],
  [undefined, "Not known"], ["unlisted-model", "Not known"], ["sonnet-like", "Not known"],
])("groups spawner model %s under %s while respecting a known runtime", (model, provider) => {
  const file = readAgents({ hosts: [{ host: "Sample", readable: true, agents: [
    { name: "spawned", runtime: "spawner-run", model },
    { name: "native", runtime: "codex", model },
  ] }] })
  const runs = hostCards(file, [], indexItems([]))[0]!.runs
  const rows = agentSummary(runs, "provider")
  expect(rows.find(({ runs }) => runs.some(({ name }) => name === "spawned"))?.name).toBe(provider)
  expect(rows.find(({ runs }) => runs.some(({ name }) => name === "native"))?.name).toBe("codex")
})

test("only the free-place wait keeps an unknown state out of unknown activity", () => {
  const file = readAgents({ hosts: [{ host: "Sample", readable: true, agents: [
    { runtime: "codex", role: "test", state: "unknown", wait: "place" },
    { runtime: "codex", role: "test", state: "unknown", wait: "a_free_place" },
  ] }] })
  const [placed, other] = hostCards(file, [], indexItems([]))[0]!.runs
  expect(reportedActivity(placed!)).toBe("waiting")
  expect(reportedActivity(other!)).toBe("unknown activity")
})
