import { describe, expect, test } from "vitest"
import { loadFile } from "./load"
import { readPlan } from "./plan"
import { readAgents } from "./agents"

const reply = (body: string, status = 200, type = "application/json") => () =>
  Promise.resolve(new Response(body, { status, headers: { "content-type": type } }))

describe("loading a file beside the page", () => {
  const read = (raw: unknown) => raw

  test("a file is missing when the server has none or answers with its page; a failed request is not that", async () => {
    expect(await loadFile("./x.json", read, reply("", 404))).toEqual({ ok: false, reason: "missing" })
    expect(await loadFile("./x.json", read, reply("<html>", 200, "text/html"))).toEqual({ ok: false, reason: "missing" })
    expect(await loadFile("./x.json", read, () => Promise.reject(new Error("offline")))).toEqual({ ok: false, reason: "broken" })
  })

  test("a file is broken when it is no JSON or does not have the expected shape", async () => {
    expect(await loadFile("./x.json", read, reply("{"))).toEqual({ ok: false, reason: "broken" })
    expect(await loadFile("./plan.json", readPlan, reply('{"items":3}'))).toEqual({ ok: false, reason: "broken" })
  })

  test("a good file is read", async () => {
    expect(await loadFile("./x.json", read, reply("[1]"))).toEqual({ ok: true, data: [1] })
  })
})

describe("plan.json", () => {
  const item = { project: "alpha", id: "A", key: "alpha:A", title: "One", state: "open" }

  test("fills what an item leaves out and counts what it cannot read", () => {
    const plan = readPlan({ generated: "2030-01-01T00:00:00Z", head_seq: 7, items: [item, { id: "B" }, { ...item, key: "alpha:C", state: "lost" }, null] })
    expect(plan.unreadable).toBe(3)
    expect(plan.headSeq).toBe(7)
    expect(plan.items).toEqual([
      expect.objectContaining({ key: "alpha:A", track: null, priority: null, dependsOn: [], evidence: [], waitsOnOperator: false, description: "" }),
    ])
    expect(plan.fleet).toEqual([])
    expect(plan.agentsView).toBeNull()
  })

  test("reads host samples and the older agents view", () => {
    const plan = readPlan({
      items: [],
      fleet: { hosts: [{ host_id: "h1", sample: { cpu_percent: 12, ram_available_bytes: null, disk_free_bytes: 5 } }] },
      agents_view: { generated_at: "2030-01-01T00:00:00Z", hosts: [{ host: "h1", readable: false, reason: "not_collected", agents: [] }] },
    })
    expect(plan.fleet).toEqual([{ host: "h1", cpuPercent: 12, ramAvailableBytes: null, diskFreeBytes: 5 }])
    expect(plan.agentsView?.hosts[0]).toMatchObject({ host: "h1", readable: false, reason: "not_collected", collectedAt: null, failedSources: [] })
    expect(plan.agentsViewUnread).toBe(false)
  })

  test("an older agents view that cannot be read is said to be so, an absent one is not", () => {
    const host = (over: object) => ({ hosts: [{ host: "h1", agents: [], ...over }] })
    for (const view of [{ hosts: null }, {}, "no", host({ agents: 7 }), host({ failed_sources: null })]) {
      expect(readPlan({ items: [], agents_view: view }).agentsViewUnread, JSON.stringify(view)).toBe(true)
    }
    for (const view of [undefined, null, host({ agents: null })]) {
      expect(readPlan({ items: [], agents_view: view }).agentsViewUnread, JSON.stringify(view)).toBe(false)
    }
  })
})

describe("agents.json", () => {
  test("refuses a file without hosts", () => {
    expect(() => readAgents({})).toThrow()
  })
})
