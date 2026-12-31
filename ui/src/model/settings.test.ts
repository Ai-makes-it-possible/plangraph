import { describe, expect, test } from "vitest"
import { readSettings, type Setting } from "@/data/settings"
import { settingSection, settingSections, groupSettings, stateOf, wishState } from "./settings"

const row = (over: Record<string, unknown> = {}) => ({
  id: "deploy/a.toml#max_writers.alpha",
  subject: "Places and limits",
  name: "Writers on alpha",
  value: "3",
  default: null,
  hidden: false,
  file: "deploy/a.toml",
  line: 7,
  hosts: "alpha",
  projects: "all",
  in_force: "yes",
  running: "3",
  reason: null,
  answered_at: "2030-01-02T11:59:00Z",
  ...over,
})

const read = (rows: unknown[]) => readSettings({ schema: 1, generated_at: "2030-01-02T12:00:00Z", settings: rows, faults: [] })
const NOW = Date.parse("2030-01-02T12:00:00Z")

describe("settings.json", () => {
  test("keeps every field, and counts rows it cannot use", () => {
    const file = read([row(), { name: "no id" }, 7])
    expect(file.unreadable).toBe(2)
    expect(file.settings[0]).toMatchObject({ value: "3", line: 7, inForce: "yes", answeredAt: "2030-01-02T11:59:00Z" })
  })

  test("a state it does not know is unknown, never in force", () => {
    expect(read([row({ in_force: "maybe" })]).settings[0]!.inForce).toBe("unknown")
  })

  test("a file without a list is broken", () => {
    expect(() => readSettings({ schema: 1 })).toThrow()
  })
})

const settings = (): Setting[] =>
  read([
    row({ id: "a", subject: "Zebra", name: "Last subject" }),
    row({ id: "b", subject: "Routes", name: "Models of route auto" }),
    row({ id: "c", subject: "Models", name: "Models that review a change", value: "vendor/reviewer-b" }),
    row({ id: "d", name: "Writers on beta", hosts: "beta", in_force: "no", running: "2" }),
    row({ id: "e" }),
  ]).settings

describe("the page Settings", () => {
  test("groups by subject in a fixed order, what differs first", () => {
    const groups = groupSettings(settings(), "", false)
    expect(groups.map((g) => g.subject)).toEqual(["Places and limits", "Models", "Routes", "Zebra"])
    expect(groups[0]!.settings.map((s) => s.id)).toEqual(["d", "e"])
  })

  test("searches every word in name, value, computer and file", () => {
    const found = (query: string) => groupSettings(settings(), query, false).flatMap((g) => g.settings.map((s) => s.id))
    expect(found("writers BETA")).toEqual(["d"])
    expect(found("reviewer-b")).toEqual(["c"])
    expect(found("deploy/a.toml writers")).toEqual(["d", "e"])
    expect(found("nothing")).toEqual([])
  })

  test("narrows to what differs", () => {
    expect(groupSettings(settings(), "", true).flatMap((g) => g.settings.map((s) => s.id))).toEqual(["d"])
  })

  test("says whether a setting is in force", () => {
    const state = (over: Record<string, unknown>) => stateOf(read([row(over)]).settings[0]!, NOW)
    expect(state({})).toBe("In force")
    expect(state({ in_force: "no", running: "2" })).toBe("Differs: the service runs with 2")
    expect(state({ in_force: "unknown", running: null, reason: "the timer is not active", answered_at: "2030-01-02T09:00:00Z" })).toBe(
      "Unknown: the timer is not active. Last answer 3 h 0 min ago.",
    )
    expect(state({ in_force: "unknown", running: null, reason: "no report", answered_at: null })).toBe("Unknown: no report. Never answered.")
  })

  test("names the computer a value was read on, as settings.json writes it", () => {
    const state = (over: Record<string, unknown>) => stateOf(read([row({ seen_on: "alpha", ...over })]).settings[0]!, NOW)
    expect(state({})).toBe("In force on alpha")
    expect(state({ in_force: "no", running: "2" })).toBe("Differs on alpha: the service runs with 2")
  })

  test("describes registry limits as readings from the computer", () => {
    const setting = (over: Record<string, unknown> = {}) =>
      read([row({ registry: true, seen_on: "alpha", ...over })]).settings[0]!
    expect(stateOf(setting(), NOW)).toBe("Read by this computer (alpha)")
    expect(stateOf(setting({ in_force: "no", running: "2" }), NOW)).toBe("Differs on alpha: this computer read 2")
    expect(stateOf(setting({ in_force: "unknown", running: null }), NOW)).toContain("Not known")
    const wish = { seq: 17, value: 3, at: "2030-01-02T11:58:00Z", unreadable: false }
    expect(wishState(setting(), wish, undefined)).toBe("Read by this computer")
    expect(wishState(setting({ in_force: "unknown" }), wish, undefined)).toBe("Saved")
  })

  test("the source edit and even a matching stale report leave a proposal waiting", () => {
    const wish = { seq: 17, value: 4, at: "2030-01-02T12:00:00Z", unreadable: false }
    const pull = { seq: 17, state: "waiting" as const, target: 4, link: null, reason: null }
    const state = (over: Record<string, unknown>) => wishState(read([row({ value: "4", ...over })]).settings[0]!, wish, pull)
    expect(state({ running: null })).toBe("Waiting")
    expect(state({ running: "3", answered_at: wish.at })).toBe("Waiting")
    expect(state({ running: "4" })).toBe("Waiting")
    expect(state({ value: "3", running: "4", answered_at: wish.at })).toBe("Waiting")
    expect(state({ running: "4", answered_at: wish.at })).toBe("In force")
  })
})

test("setting ids identify the computer, provider, model, policy part or program", () => {
  expect([
    "hosts.json#hosts.maple.max", "configuration/hosts/maple.toml#limits.disk",
    "catalog/ai-registry.json#providers.sample.enabled", "catalog/ai-registry.json#models.draft-1.2-plus.name",
    "policy.toml#policy.dispatch.wait", "deploy/feeder/policy.toml#batch_max_items",
    "mystery.conf", "unsectioned",
  ].map(settingSection)).toEqual(["maple", "maple", "sample", "draft-1.2-plus", "Dispatch", "Feeder", "Mystery", "Unsectioned"])
})

test("every published setting belongs to one section in its original area", () => {
  const { settings } = readSettings({ settings: [
    row({ id: "hosts.json#hosts.maple.enabled" }),
    row({ id: "configuration/hosts/alder.toml#enabled", subject: "Computers" }),
    row({ id: "unsectioned", subject: "Other" }),
    row({ id: "mystery.conf#one", subject: "Page" }),
    row({ id: "mystery.conf#two", subject: "Page" }),
  ] })
  const areas = groupSettings(settings, "", false)
  const sections = areas.flatMap(({ subject, settings }) => [...settingSections(settings)].map(([name, entries]) =>
    [subject, name, entries.map(({ id }) => id)]))
  expect(sections).toEqual([
    ["Places and limits", "maple", ["hosts.json#hosts.maple.enabled"]],
    ["Computers", "alder", ["configuration/hosts/alder.toml#enabled"]],
    ["Page", "Mystery", ["mystery.conf#one", "mystery.conf#two"]],
    ["Other", "Unsectioned", ["unsectioned"]],
  ])
})
