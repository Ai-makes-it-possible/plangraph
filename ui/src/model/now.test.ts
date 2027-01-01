import { readFileSync } from "node:fs"
import { describe, expect, test } from "vitest"
import { readAgents } from "@/data/agents"
import { formats } from "@/lib/locale"
import { hostMetrics } from "@/pages/ResourceHistory"
import { readPlan } from "@/data/plan"
import { indexItems } from "./details"
import { hostCards, meters, reasonWords, stateWords } from "./now"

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

// "amber-old" is what an older registry called the same computer.
const sample = (host: string) => ({ host, cpuPercent: null, ramAvailableBytes: null, diskFreeBytes: null })
const fleet = [{ ...sample("amber"), cpuPercent: 12.4, ramAvailableBytes: 8e9 }, sample("amber-old"), sample("quiet")]

describe("host cards", () => {
  const cards = hostCards(file, fleet, index)

  test("only the hosts that the agent file names, read hosts first", () => {
    expect(cards.map((c) => [c.host, c.readable])).toEqual([["amber", true], ["zed", false]])
  })

  test("a computer whose disk another drive limits says which, by the field of the file alone", () => {
    const read = (limited_by_drive: unknown) => hostCards(readAgents({ hosts: [{ host: "amber", readable: true, agents: [], limited_by_drive }] }), [], index)[0]!.limit
    expect(read("D:")).toBe("Limited by drive D:")
    for (const other of [undefined, null, "", "d:", "D", "DD:", "D:\\data", 4]) expect(read(other)).toBeNull()
  })

  test("the fleet part gives the load of a named host by its id, whatever it is called", () => {
    const named = readAgents({ hosts: [{ host: "amber", host_id: "h-1", readable: true, agents: [] }] })
    const cards = hostCards(named, [{ ...sample("h-1"), cpuPercent: 40 }, sample("amber-old")], index)
    expect(cards.map((c) => [c.host, c.load.cpu])).toEqual([["amber", "40 %"]])
  })

  test("without a file of agents, or with one that names no host, the fleet part stands", () => {
    for (const [agents, reason] of [[null, "No list of agents."], [readAgents({ hosts: [] }), "No data about its agents."]] as const) {
      expect(hostCards(agents, fleet, index).map((c) => [c.host, c.reason])).toEqual([["amber", reason], ["amber-old", reason], ["quiet", reason]])
    }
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
    expect(cards[0]!.load).toEqual({ cpu: "12 %", ram: "7.45 GiB", diskFreeBytes: null })
    expect(cards[1]!.load).toEqual({ cpu: null, ram: null, diskFreeBytes: null })
  })

  test("every reason that pg-spawnd may publish for a computer or a source is a sentence", () => {
    // The publisher keeps only the reasons of this schema and writes "unreadable" for any other of a host.
    const schema = JSON.parse(readFileSync(new URL("../../../src/plangraph/web/agents_schema.json", import.meta.url), "utf8"))
    const written: string[] = [...schema.reasons, ...Object.values(schema.failed_sources).flat() as string[], "unreadable"]
    // Each says only what holds at every place that writes the word.
    const sentences = {
      not_collected: "Its agents have not been collected.",
      source_unreadable: "No list of its agents was read.",
      unreadable: "Its agents are not known in full; the exact reason is not given.",
      invalid_response: "No usable answer from this computer was read.",
      no_route: "No way to reach this computer is set up.",
      ssh_failed: "Asking this computer for its agents failed.",
      timeout: "No result came in time.",
      config_unreadable: "The configuration holds no usable list of computers.",
      scrub_words_unavailable: "The list of words to hold back could not be used, so nothing of it is published.",
      missing: "A file or folder of it was not found.",
      denied: "Reading a file or folder of it is not allowed.",
      invalid: "Something in it is not valid.",
    }
    expect(Object.keys(sentences).sort()).toEqual([...new Set(written)].sort())
    for (const [code, sentence] of Object.entries(sentences)) expect(reasonWords(code), code).toBe(sentence)
  })

  test("a number whose measurement was cut off is not read, not unmeasured, and the runs stay complete", () => {
    const nothing = { used: null, allowed: null, total: null }
    const late = (...sources: string[]) => sources.map((source) => ({ source, reason: "timeout" }))
    const host = (failed_sources: unknown[]) =>
      hostCards(
        readAgents({ hosts: [{ host: "amber", readable: true, agents: [], failed_sources, resources: { cores: nothing, memory_gb: nothing, disk_gb: nothing, places: nothing } }] }),
        [],
        index,
      )[0]!
    const cut = host(late("memory", "places"))
    expect(meters(cut.resources!, cut.load, cut.failed).map((m) => m.text)).toEqual(["not measured", "not read", "not measured", "not read"])
    expect(cut.failed).toEqual([
      { source: "memory", reason: "No result came in time." },
      { source: "places", reason: "No result came in time." },
    ])
    // What was read in time stays; only the missing part is not read.
    const some = host(late("cores", "places"))
    const read = { ...some.resources!, cores: { used: 2, allowed: null, total: 8 }, places: { used: null, allowed: 5, total: null } }
    expect(meters(read, some.load, some.failed).map((m) => m.text).filter((_, i) => i === 0 || i === 3)).toEqual([
      "2 cores used, allowance not read, machine has 8",
      "use not read, 5 places allowed",
    ])
    expect(cut.partial).toBe(false)
    expect(host([...late("disk"), { source: "sessions", reason: "denied" }]).partial).toBe(true)
  })

  test("a number of the fleet sample is named as older, and a timeout stays said beside it", () => {
    const nothing = { used: null, allowed: null, total: null }
    const resources = { cores: nothing, memoryGb: { ...nothing, allowed: 25 }, diskGb: nothing, places: nothing }
    const load = { cpu: "12 %", ram: "7.45 GiB", diskFreeBytes: 2e11 }
    const texts = meters(resources, load, [{ source: "disk", reason: "" }]).map((m) => m.text)
    expect(texts.slice(0, 3)).toEqual([
      "older sample: 12 % of CPU in use, machine size not measured",
      "older sample: 7.45 GiB free, 25 GiB memory allowed, machine size not measured",
      "not read, older sample: 186.26 GiB free, machine size not read",
    ])
  })

  test("reasons and states are words, unknown ones stay readable", () => {
    expect(reasonWords("not_collected")).toBe("Its agents have not been collected.")
    expect(reasonWords("scrub_words_unavailable")).toContain("published")
    expect(reasonWords("disk_full")).toBe("Reason: disk_full")
    expect(reasonWords(null)).toBe("No reason is given.")
    expect(stateWords("blocked")).toBe("Blocked")
  })
})

test("a disk summary distinguishes an exhausted allowance from an absent allowance", () => {
  const disk = (allowed: number | null) => {
    const agents = readAgents({ hosts: [{ host: "Alder", readable: true, agents: [],
      resources: { disk_gb: { used: 20, total: 100, allowed } },
    }] })
    const card = hostCards(agents, [], index)[0]!
    return hostMetrics(card, undefined, formats("en")).metrics[2]
  }
  expect(disk(0)).toMatchObject({ compact: "20 of 0 GiB", share: 1, capacityScale: false })
  expect(disk(null)).toMatchObject({ compact: "20 of 100 GiB", share: 0.2, capacityScale: true })
})
