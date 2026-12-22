import { describe, expect, test } from "vitest"
import { readAgents } from "@/data/agents"
import { readPlan } from "@/data/plan"
import { indexItems } from "./details"
import { hostCards, reasonWords, stateWords } from "./now"

const index = indexItems(readPlan({ items: [{ project: "alpha", id: "A", key: "alpha:A", title: "First", state: "open" }] }).items)

const file = readAgents({
  hosts: [
    { host: "zed", readable: false, reason: "not_collected", agents: [] },
    {
      host: "amber",
      readable: true,
      collected_at: "2030-01-01T00:00:00Z",
      failed_sources: [{ source: "sessions", reason: "unreadable" }],
      agents: [
        { name: "old", runtime: "claude", model: "m1", item: "alpha:A", state: "working", age_s: 900 },
        { name: "new", runtime: "spawner-run", role: "review", item: "A", project: "alpha", state: "odd_state", age_s: 5 },
        { name: "none", item: "elsewhere:Z" },
      ],
    },
  ],
})

const fleet = [{ host: "amber", cpuPercent: 12.4, ramAvailableBytes: 8e9, diskFreeBytes: null }, { host: "quiet", cpuPercent: null, ramAvailableBytes: null, diskFreeBytes: null }]

describe("host cards", () => {
  const cards = hostCards(file, fleet, index)

  test("one card per host of either source, read hosts first", () => {
    expect(cards.map((c) => [c.host, c.readable])).toEqual([["amber", true], ["quiet", false], ["zed", false]])
    expect(cards[1]!.reason).toBe("No data about its agents.")
  })

  test("runs carry role or runtime, the item and the state in words, newest first", () => {
    const runs = cards[0]!.runs
    expect(runs.map((r) => [r.name, r.kind, r.state])).toEqual([
      ["new", "review", "Odd state"],
      ["old", "Claude session", "Working"],
      ["none", "Agent", null],
    ])
    expect(runs[0]!.item?.key).toBe("alpha:A")
    expect(runs[1]!.item?.key).toBe("alpha:A")
    expect(runs[2]).toMatchObject({ item: undefined, itemText: "elsewhere:Z", ageS: null })
  })

  test("load, memory and disk only where the plan holds them", () => {
    expect(cards[0]!.load).toEqual({ cpu: "12 %", ram: "8.0 GB", disk: null })
    expect(cards[2]!.load).toEqual({ cpu: null, ram: null, disk: null })
  })

  test("reasons and states are words, unknown ones stay readable", () => {
    expect(reasonWords("not_collected")).toBe("Its agents have not been collected.")
    expect(reasonWords("scrub_words_unavailable")).toContain("publish")
    expect(reasonWords("disk_full")).toBe("disk full")
    expect(reasonWords(null)).toBe("No reason is given.")
    expect(stateWords("blocked")).toBe("Blocked")
  })
})
