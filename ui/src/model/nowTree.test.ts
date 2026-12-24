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
