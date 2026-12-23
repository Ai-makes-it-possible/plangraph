import { describe, expect, test } from "vitest"
import { readPlan } from "@/data/plan"
import { decisionParts } from "./decisionParts"
import { parseRef, refHref } from "./refs"

describe("the lines under Decision parts:", () => {
  const parts = (...lines: string[]) => decisionParts(["The question.", "", "Decision parts:", ...lines].join("\n"))

  test("each form is read and the block is not part of the text", () => {
    expect(parts("Ref: item:alpha:A", "Ref: #3", "Recommended: green", "No default: it is a matter of taste.", "Several answers: yes", "Live: read 2030-01-02T10:00:00.5+01:00 the gate log")).toEqual({
      body: "The question.",
      refs: ["item:alpha:A", "#3"],
      recommended: "green",
      noDefault: "it is a matter of taste.",
      several: true,
      live: { read: true, at: "2030-01-02T10:00:00.5+01:00", source: "the gate log" },
    })
    expect(parts("Live: no").live).toEqual({ read: false })
  })

  test("a doubled, unknown or broken line counts as missing", () => {
    const empty = { body: "The question.", refs: [], recommended: null, noDefault: null, several: false, live: null }
    expect(parts("Live: no", "Live: no")).toEqual(empty)
    expect(parts("No default: a", "No default: b", "Several answers: yes", "Several answers: yes")).toEqual(empty)
    expect(parts("No default:", "Several answers: no", "Live: maybe", "Colour: red", "Ref:")).toEqual(empty)
    for (const live of ["Live: read", "Live: read yesterday the log", "Live: read 2030-01-02T10:00:00Z", "Live: read 2030-02-30T10:00:00Z the log", "Live: read 2030-01-02 10:00 the log", "live: no"]) {
      expect(parts(live).live).toBeNull()
    }
  })

  test("without the heading all is text", () => {
    expect(decisionParts("Ref: #3\nLive: no")).toEqual({ body: "Ref: #3\nLive: no", refs: [], recommended: null, noDefault: null, several: false, live: null })
  })

  test("the block ends at the first blank line, and what follows is text", () => {
    expect(parts("Live: no", "  ", "Ref: #3", "Several answers: yes")).toEqual({
      body: "The question.\n\nRef: #3\nSeveral answers: yes",
      refs: [],
      recommended: null,
      noDefault: null,
      several: false,
      live: { read: false },
    })
  })

  test("a second heading makes all lines count as missing", () => {
    expect(parts("Ref: #3", "Live: no", "", "More text.", "", "Decision parts:", "No default: a")).toEqual({
      body: "The question.\n\nMore text.",
      refs: [],
      recommended: null,
      noDefault: null,
      several: false,
      live: null,
    })
  })

  test("the same reference twice counts once", () => {
    expect(parts("Ref: #3", "Ref: #3", "Live: no")).toMatchObject({ refs: ["#3"], live: { read: false } })
  })
})

describe("references", () => {
  const table = readPlan({ items: [], repositories: { alpha: "example-org/alpha", sheds: "example-org/sheds", evil: "https://elsewhere.invalid/x", up: "../x" } }).repositories
  const href = (text: string) => refHref(parseRef(text, "alpha"), table)

  test("an address is built only from the table of repositories", () => {
    expect(href("pr:#12")).toBe("https://github.com/example-org/alpha/pull/12")
    expect(href("#12")).toBe("https://github.com/example-org/alpha/pull/12")
    expect(href("pr:sheds#4")).toBe("https://github.com/example-org/sheds/pull/4")
    expect(href("doc:docs/signs.md")).toBe("https://github.com/example-org/alpha/blob/HEAD/docs/signs.md")
    expect(href("doc:sheds:plan.md")).toBe("https://github.com/example-org/sheds/blob/HEAD/plan.md")
    for (const text of ["pr:unknown#1", "pr:evil#1", "pr:up#1", "item:alpha:A", "D-3"]) expect(href(text)).toBeNull()
  })

  test("what is no form stays text", () => {
    for (const text of [
      "https://elsewhere.invalid/pull/1",
      "javascript:alert(1)",
      "pr:12x",
      "pr:a/b#1",
      "doc:../secret",
      "doc:/etc/hosts",
      "doc:a/./b",
      "doc:https://elsewhere.invalid",
      "doc:",
      "item:<img>",
      "decision:12",
      "D-",
      "see #3",
    ]) {
      expect(parseRef(text, "alpha"), text).toEqual({ kind: "other", text })
    }
  })

  test("item and decision forms name their target", () => {
    expect(parseRef("item:beta:B-1", "alpha")).toMatchObject({ kind: "item", key: "beta:B-1" })
    expect(parseRef("item:B-1", "alpha")).toMatchObject({ kind: "item", key: "alpha:B-1" })
    expect(parseRef("beta:B-1", "alpha")).toMatchObject({ kind: "item", key: "beta:B-1" })
    expect(parseRef("decision:D-12", "alpha")).toMatchObject({ kind: "decision", id: "D-12" })
  })

  test("decision texts are read from the plan file", () => {
    expect(readPlan({ items: [], decision_text: { "D-1": "Use signs.", "D-2": 4 } }).decisionText).toEqual(new Map([["D-1", "Use signs."]]))
  })
})
