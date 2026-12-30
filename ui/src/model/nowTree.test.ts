import { describe, expect, test } from "vitest"
import { readAgents } from "@/data/agents"
import { indexItems } from "./details"
import { hostCards } from "./now"
import { trees, type TreeNode } from "./nowTree"

const host = (name: string, agents: Record<string, unknown>[]) => ({ host: name, readable: true, agents })
const forest = (...hosts: unknown[]) => trees(hostCards(readAgents({ hosts }), [], indexItems([])))
const shape = (nodes: TreeNode[]): unknown[] => nodes.map((n) => [n.name, n.host, n.ended, n.wait, shape(n.children)])

describe("who started whom", () => {
  test("a tree over two computers, with what each agent waits for", () => {
    const found = forest(
      host("one", [{ name: "lead", wait: "agents" }, { name: "seat", parent: "writer", wait: "owner" }]),
      host("two", [{ name: "writer", parent: "lead", wait: "tests" }]),
    )
    expect(shape(found)).toEqual([["lead", "one", false, "its agents", [["writer", "two", false, "tests", [["seat", "one", false, "an answer of the owner", []]]]]]])
  })

  test("an explicitly unknown coordinator keeps its parent and loses the leftover wait", () => {
    const parent = "Sample planning coordinator"
    const queued = "Sample queued coordinator"
    const retained = "Sample retained writer"
    const child = "Sample web coordinator"
    const found = forest(
      host("one", [{ name: parent, runtime: "claude", role: "coordinator", state: "waiting", wait: "next_event" }]),
      host("two", [
        { name: child, runtime: "codex", role: "coordinator", parent, state: "unknown", wait: "owner" },
        { name: queued, runtime: "spawner-run", model: "gpt-6.2-sol", parent, state: "unknown", wait: "place" },
      ]),
      { host: "three", readable: false, agents: [{ name: retained, parent, state: "waiting", wait: "build" }] },
    )
    expect(shape(found)).toEqual([[parent, "one", false, "next event", [
      [queued, "two", false, "a free place", []],
      [retained, "three", false, "a build", []],
      [child, "two", false, null, []],
    ]]])
    expect(found[0]?.children.map(({ old }) => old)).toEqual([false, true, false])
  })

  test("an agent without a parent and without agents of its own is in no tree", () => {
    expect(forest(host("one", [{ name: "alone" }, { name: "other" }]))).toEqual([])
  })

  test("a parent that has ended still holds its agents", () => {
    const found = forest(host("one", [{ name: "b", parent: "gone" }, { name: "a", parent: "gone" }]))
    expect(shape(found)).toEqual([["gone", null, true, null, [["a", "one", false, null, []], ["b", "one", false, null, []]]]])
  })

  test("agents that name each other are shown once and end", () => {
    const found = forest(host("one", [{ name: "a", parent: "b" }, { name: "b", parent: "a" }, { name: "c", parent: "c" }]))
    expect(shape(found)).toEqual([["b", "one", false, null, [["a", "one", false, null, []]]]])
  })

  test("every wait has words", () => {
    const codes = ["owner", "place", "review", "run", "tests", "build", "ci", "merge_queue", "agents"]
    const agents = codes.map((wait) => ({ name: wait, parent: "gone", wait }))
    const words = forest(host("one", agents))[0]!.children.map((n) => [n.name, n.wait])
    expect(Object.fromEntries(words)).toEqual({
      owner: "an answer of the owner",
      place: "a free place",
      review: "a review",
      run: "a run that it started",
      tests: "tests",
      build: "a build",
      ci: "CI of a pull request",
      merge_queue: "the merge queue",
      agents: "its agents",
    })
  })
})

describe("which of two agents of one name is meant", () => {
  const under = (nodes: TreeNode[]) => nodes.map((n) => [n.host, n.unsure, n.children.map((c) => `${c.host}/${c.name}`)])

  test("a name that two computers use points to neither of them", () => {
    const found = forest(
      host("one", [{ name: "lead", id: "run-a" }]),
      host("two", [{ name: "lead", id: "run-b" }, { name: "writer", id: "run-c", parent: "lead" }]),
    )
    expect(under(found)).toEqual([[null, true, ["two/writer"]]])
  })

  test("the id of the parent picks one of two namesakes on the same computer", () => {
    const found = forest(
      host("one", [
        { name: "x", id: "1-10", state: "first" },
        { name: "x", id: "2-20", wait: "agents" },
        { name: "kid", id: "3-30", parent: "x", parent_id: "2-20" },
      ]),
    )
    expect(found.map((n) => [n.name, n.wait, n.unsure, n.children.map((c) => c.name)])).toEqual([["x", "its agents", false, ["kid"]]])
  })

  test("a parent that is named by an id and no longer runs is not mistaken for a namesake", () => {
    const found = forest(host("one", [{ name: "x", id: "9-90" }, { name: "kid", id: "3-30", parent: "x", parent_id: "2-20" }]))
    expect(found.map((n) => [n.name, n.ended, n.children.map((c) => c.name)])).toEqual([["x", true, ["kid"]]])
  })

  test("a run of a computer that stopped answering is marked old in the tree", () => {
    const silent = { host: "two", readable: false, reason: "timeout", agents: [{ name: "writer", parent: "lead", wait: "tests" }] }
    const found = forest(host("one", [{ name: "lead" }]), silent)
    expect(found.map((n) => [n.old, n.children.map((c) => [c.name, c.old])])).toEqual([[false, [["writer", true]]]])
  })
})
