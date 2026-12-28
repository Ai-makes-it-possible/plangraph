// One test per review finding that needs no browser; the number is the finding's.
import { readFileSync } from "node:fs"
import { describe, expect, test } from "vitest"
import { readAgents } from "@/data/agents"
import { phaseKey, readGroups } from "@/data/groups"
import { loadFile } from "@/data/load"
import { readPlan } from "@/data/plan"
import { pullUrl, readPulls } from "@/data/pulls"
import { secondsSince } from "@/lib/format"
import { parseHash } from "@/lib/route"
import { indexItems } from "./details"
import { chainLength, layoutGraph, type LayoutInput } from "./layout"
import { hostCards, meters } from "./now"
import { reasonText } from "./pulls"
import { jobQueue } from "./queue"
import { Recent } from "./recent"
import { AREA, composeScene, linksOf, phaseBox, restLinks, ROWS_OVER } from "./scene"
import { chosen, search } from "./search"
import { buildTree, OTHER } from "./tree"
import { keepCentre, pinnedNames, PINNED, reveal, revealIn, startView, type View } from "./view"
import { singleWorker } from "./worker"

const item = (id: string, extra = {}) => ({ project: "alpha", id, key: `alpha:${id}`, title: `Title of ${id}`, state: "open", track: "STORE", ...extra })
const items = (entries: object[]) => readPlan({ items: entries }).items

const screenOf = (rect: { x: number; y: number; width: number; height: number }, v: View) => ({
  left: rect.x * v.zoom + v.x,
  top: rect.y * v.zoom + v.y,
  right: (rect.x + rect.width) * v.zoom + v.x,
  bottom: (rect.y + rect.height) * v.zoom + v.y,
})

describe("views", () => {
  const size = { width: 1000, height: 600 }
  const area = { x: 0, y: 0, width: 900, height: 2000 }
  const deep = { x: 20, y: 1800, width: 232, height: 132 }

  test("1: a window that changes its size keeps the centre and the zoom", () => {
    const view = { zoom: 0.5, x: -100, y: 40 }
    const next = keepCentre(view, size, { width: 600, height: 500 })
    const centre = (v: View, s: typeof size) => [(s.width / 2 - v.x) / v.zoom, (s.height / 2 - v.y) / v.zoom]
    expect(next.zoom).toBe(0.5)
    expect(centre(next, { width: 600, height: 500 })).toEqual(centre(view, size))
  })

  test("1: a box that is on screen does not move the view", () => {
    const view = { zoom: 1, x: 40, y: 40 }
    expect(reveal(view, { x: 0, y: 0, width: 200, height: 100 }, size)).toEqual(view)
  })

  test("2: a phase deep in a group stays below the bar that carries the group's name", () => {
    const view = revealIn({ zoom: 1, x: 20, y: 20 }, deep, area, size)
    const phase = screenOf(deep, view)
    expect(phase.top).toBeGreaterThanOrEqual(PINNED)
    expect(phase.bottom).toBeLessThanOrEqual(size.height)
    const [pinned] = pinnedNames([{ id: "g:a", rect: area }], view, size)
    expect(pinned).toMatchObject({ id: "g:a", left: expect.any(Number) })
    expect(pinned!.left).toBeGreaterThanOrEqual(0)
  })

  test("2: name and phase that fit together are both shown, without the bar", () => {
    const near = { x: 20, y: 100, width: 232, height: 132 }
    const view = revealIn({ zoom: 1, x: -400, y: -300 }, near, area, size)
    expect(screenOf(near, view).bottom).toBeLessThanOrEqual(size.height)
    expect(screenOf(area, view).top).toBeGreaterThanOrEqual(0)
    expect(pinnedNames([{ id: "g:a", rect: area }], view, size)).toEqual([])
  })

  test("4: a graph too large to read shows its beginning at the smallest readable size", () => {
    const rects = Array.from({ length: 150 }, (_, i) => ({ x: (i % 10) * 290, y: Math.floor(i / 10) * 100 + (i % 10 ? 0 : 50), width: 232, height: 76 }))
    const view = startView(rects, -1, size, 0.86)
    expect(view.zoom).toBe(0.86)
    expect(screenOf(rects[0]!, view).left).toBeGreaterThanOrEqual(0)
    expect(screenOf(rects[0]!, view).top).toBeGreaterThanOrEqual(0)
    expect(screenOf(rects[0]!, view).bottom).toBeLessThanOrEqual(size.height)
    const marked = startView(rects, 77, size, 0.86)
    expect(screenOf(rects[77]!, marked).left).toBeGreaterThan(0)
    expect(screenOf(rects[77]!, marked).bottom).toBeLessThan(size.height)
  })
})

describe("layout work", () => {
  test("7: the limit of a layout that hung does not stop the worker of the next one", async () => {
    const stopped: number[] = []
    let workers = 0
    const engine = singleWorker(() => {
      const worker = ++workers
      return {
        // A worker that has been ended answers nothing more.
        layout: (graph) => new Promise((done) => graph.id === "hangs" || setTimeout(() => stopped.includes(worker) || done(graph), 200)),
        terminateWorker: () => stopped.push(worker),
      }
    }, 300)
    const first = engine({ id: "hangs" })
    // Asked for while the first one still has time, and answered only after that time is over.
    await new Promise((done) => setTimeout(done, 200))
    const second = engine({ id: "next" })
    const third = engine({ id: "last" })
    await expect(first).rejects.toThrow("too long")
    await expect(second).resolves.toEqual({ id: "next" })
    await expect(third).resolves.toEqual({ id: "last" })
    expect(stopped).toEqual([1])
  })

  test("8: one job runs, and of the waiting ones only the newest", async () => {
    const submit = jobQueue()
    const ran: string[] = []
    let release!: () => void
    const held = new Promise<void>((done) => (release = done))
    const job = (name: string, wait?: Promise<void>) => async () => {
      ran.push(name)
      await wait
      return name
    }
    const first = submit("scene", job("a", held))
    await Promise.resolve()
    submit("scene", job("b"))
    const newest = submit("scene", job("c"))
    const other = submit("items", job("d"))
    release()
    await expect(first.done).resolves.toBe("a")
    await expect(newest.done).resolves.toBe("c")
    await expect(other.done).resolves.toBe("d")
    expect(ran).toEqual(["a", "c", "d"])
    const dropped = submit("scene", job("e"))
    dropped.drop()
    await new Promise((done) => setTimeout(done, 0))
    expect(ran).not.toContain("e")
  })

  test("10: the results of the last 20 pictures are kept, older ones are dropped", () => {
    const kept = new Recent<number>()
    for (let i = 0; i < 20; i++) kept.set(`${i}`, i)
    expect(kept.get("0")).toBe(0)
    kept.set("20", 20)
    expect(kept.get("1")).toBeUndefined()
    expect(kept.get("0")).toBe(0)
    expect(kept.get("20")).toBe(20)
  })

  test("13: the length of a chain into a cycle does not depend on the order of the edges", () => {
    const edge = (source: string, target: string) => ({ source, target })
    const cycle = Array.from({ length: 8 }, (_, i) => edge(`c${i}`, `c${(i + 1) % 8}`))
    const path = Array.from({ length: 5 }, (_, i) => edge(`p${i}`, i === 4 ? "c3" : `p${i + 1}`))
    const orders = [[...cycle, ...path], [...path, ...cycle], [...cycle, ...path].reverse()]
    expect(orders.map(chainLength)).toEqual([13, 13, 13])
  })

  const fallback = (phases: number) => {
    const list = items(Array.from({ length: phases }, (_, i) => item(`P${i}`, { track: `P${i}`, depends_on: i ? [`alpha:P${i - 1}`] : [] })))
    return buildTree(list, "alpha", readGroups({ schema: 1, groups: [] }))
  }

  test("35: a group of more than 40 phases stands in rows, without routing until one is picked", async () => {
    const calls: LayoutInput[] = []
    const layout = (input: LayoutInput) => {
      calls.push(input)
      return layoutGraph(() => Promise.reject(new Error("no engine")), input)
    }
    const tree = fallback(ROWS_OVER + 3)
    const open = new Set([OTHER])
    const scene = await composeScene(tree, open, { width: 1440, height: 800 }, layout)
    expect(calls[0]!.edges).toEqual([])
    expect(scene.boxes.filter((b) => b.kind === "phase")).toHaveLength(ROWS_OVER + 3)
    expect(restLinks(tree, open)).toEqual([])
    expect(linksOf(tree, open, phaseBox("P5")).length).toBeGreaterThan(0)
    // The arrows of one phase are simple curves too: no way around so many boxes is worked out.
    expect(linksOf(tree, open, phaseBox("P5")).filter((l) => !l.plain)).toEqual([])
    expect(linksOf(fallback(ROWS_OVER), open, phaseBox("P5")).filter((l) => l.plain)).toEqual([])
    expect(restLinks(fallback(ROWS_OVER), open).length).toBeGreaterThan(0)
  })

  test("B: the top row of an open group keeps the distance of its sides from the title bar", async () => {
    const scene = await composeScene(fallback(3), new Set([OTHER]), { width: 1440, height: 800 }, (input) =>
      layoutGraph(() => Promise.resolve({ id: "root", children: input.nodes.map((n, i) => ({ id: n.id, x: i * 300, y: 0 })) }), input),
    )
    const area = scene.boxes.find((b) => b.kind === "area")!.rect
    const phases = scene.boxes.filter((b) => b.kind === "phase").map((b) => b.rect)
    expect(Math.min(...phases.map((p) => p.y)) - (area.y + AREA.head)).toBe(AREA.pad)
    expect(Math.min(...phases.map((p) => p.x)) - area.x).toBe(AREA.pad)
  })
})

describe("files", () => {
  const groups = (over: object) => ({ schema: 1, groups: [{ id: "data", name: "Data" }], ...over })

  test("11: a real phase called like the box of the unsorted does not take its items", () => {
    const wide = readGroups(groups({ phases: [{ project: "alpha", phase: "to be placed", group: "data" }, { project: "alpha", phase: "STORE", group: "data" }], items: [{ key: "alpha:U", phase: "STORE", shown: "not-sorted-yet" }] }))
    const list = [item("R", { track: "to be placed" }), item("U")]
    for (const order of [list, [...list].reverse()]) {
      const tree = buildTree(items(order), "alpha", wide)
      expect(tree.groups.map((g) => [g.id, g.counts.total, g.phases.flatMap((p) => p.items.map((i) => i.id))])).toEqual([
        ["data", 1, ["R"]],
        [OTHER, 1, ["U"]],
      ])
      expect(new Set(tree.groups.flatMap((g) => g.phases.map((p) => p.name))).size).toBe(2)
    }
  })

  test("12: a mapping that runs in a circle is counted as broken", () => {
    const file = readGroups(groups({ phases: [{ project: "alpha", phase: "A", same_as: "B" }, { project: "alpha", phase: "B", same_as: "A" }, { project: "alpha", phase: "C", same_as: "C" }, { project: "alpha", phase: "D", group: "data" }] }))
    expect(file.unreadable).toBe(3)
    expect(file.aliases.size).toBe(0)
    expect(file.phases.get(phaseKey("alpha", "D"))).toBe("data")
  })

  test("17, 22: a table that is no list makes the file broken", () => {
    expect(() => readGroups(groups({ phases: {} }))).toThrow()
    expect(() => readGroups(groups({ items: "x" }))).toThrow()
    expect(() => readAgents({ hosts: [{ host: "h", readable: true, agents: 3 }] })).toThrow()
    expect(() => readPulls({ schema: 1, pull_requests: {} })).toThrow()
    expect(readGroups(groups({})).unreadable).toBe(0)
  })

  test("22: one broken entry is skipped and counted", () => {
    expect(readGroups(groups({ phases: [{ phase: "A" }, 7, { project: "alpha", phase: "A", group: "gone" }] })).unreadable).toBe(3)
    const agents = readAgents({ hosts: [{ host: "h", readable: true, agents: ["x", { name: "a" }] }, {}] })
    expect(agents.unreadable).toBe(2)
    expect(agents.hosts[0]!.agents).toHaveLength(1)
    expect(readPulls({ schema: 1, pull_requests: [{ title: "no number" }] }).unreadable).toBe(1)
  })

  const reply = (status: number, type = "application/json") => () => Promise.resolve(new Response("{}", { status, headers: { "content-type": type } }))

  test("20: a redirect is refused and there is a time limit", async () => {
    let asked: RequestInit | undefined
    await loadFile("./plan.json", (v) => v, (_, init) => {
      asked = init
      return reply(200)()
    })
    expect(asked).toMatchObject({ redirect: "error", signal: expect.any(AbortSignal) })
  })

  test("21: only 404 and the start page are a missing file", async () => {
    const reason = async (get: () => Promise<Response>, limit?: number) => {
      const loaded = await loadFile("./x.json", (v) => v, get, limit)
      return loaded.ok ? "ok" : loaded.reason
    }
    expect(await reason(reply(404))).toBe("missing")
    expect(await reason(reply(200, "text/html"))).toBe("missing")
    expect(await reason(reply(500))).toBe("broken")
    expect(await reason(reply(500, "text/html"))).toBe("broken")
    expect(await reason(reply(403))).toBe("broken")
    const stalled = (_: string, init?: RequestInit) =>
      new Promise<Response>((_, reject) => init!.signal!.addEventListener("abort", () => reject(new Error("aborted"))))
    expect(await loadFile("./x.json", (v) => v, stalled, 20)).toEqual({ ok: false, reason: "broken" })
  })

  test("24: a pull request links only to its own page in the named repository", () => {
    const url = "https://github.com/owner/plan/pull/7"
    expect(pullUrl(url, "owner/plan", 7)).toBe(url)
    for (const other of ["https://elsewhere.example/owner/plan/pull/7", "http://github.com/owner/plan/pull/7", "https://github.com/other/plan/pull/7", "https://github.com/owner/plan/pull/8", "https://github.com/owner/plan/pull/7?x", "https://github.com/owner/plan/issues/7"]) {
      expect(pullUrl(other, "owner/plan", 7)).toBeNull()
    }
    expect(pullUrl(url, null, 7)).toBeNull()
  })

  test("39: a time that lies ahead has no age", () => {
    expect(secondsSince("2030-01-01T00:00:00Z", Date.parse("2029-01-01T00:00:00Z"))).toBeNull()
    expect(secondsSince("2030-01-01T00:00:30Z", Date.parse("2030-01-01T00:00:00Z"))).toBe(0)
  })
})

describe("addresses, search and lists", () => {
  test("18: both forms of the old address open the item", () => {
    for (const hash of ["#sel=alpha%3AX-1", "#v=table&sel=alpha%3AX-1", "#sel=alpha%3AX-1&q=screen", "#v=graph&sel=alpha:X-1&q=a"]) {
      expect(parseHash(hash)).toEqual({ page: "item", key: "alpha:X-1" })
    }
    expect(parseHash("#v=table")).toEqual({ page: "projects" })
    expect(parseHash("#/project/alpha?item=sel%3D1")).toMatchObject({ page: "project", item: "sel=1" })
  })

  test("30: a queued pull request keeps the publisher's detail", () => {
    const [pull] = readPulls({ schema: 1, pull_requests: [{ number: 1, waits_for: "in_queue", queue_position: 2, detail: "waiting on checks" }] }).pullRequests
    expect(reasonText(pull!)).toBe("Waits in the queue at place 2: waiting on checks")
  })

  test("31: the full key finds the item", () => {
    const list = items([item("BUILD-1"), item("BUILD-12")])
    expect(search(list, "alpha:BUILD-1", null).map((i) => i.id)).toEqual(["BUILD-1"])
  })

  test("32: Enter takes a result of what is typed, not of what was typed before", () => {
    const list = items([item("APPLE"), item("BERRY")])
    const before = { query: "app", results: search(list, "app", null) }
    expect(chosen(list, "berr", before, 0, null)?.id).toBe("BERRY")
    expect(chosen(list, "app", before, 0, null)?.id).toBe("APPLE")
  })
})

describe("hosts", () => {
  const sample = { cpuPercent: 5, ramAvailableBytes: 1e9, diskFreeBytes: 1e9 }
  const amount = { used: 3.5, allowed: 6, total: 12 }

  test("28: the agent list and the fleet sample join by the host id, else by the exact name", () => {
    const file = readAgents({ hosts: [{ host: "alpha", host_id: "alpha-1" }, { host: "beta" }] })
    const cards = hostCards(file, [{ host: "alpha-1", ...sample }, { host: "beta-1", ...sample }], indexItems([]))
    expect(cards.map((c) => [c.host, c.load.cpu])).toEqual([
      ["alpha", "5 %"],
      ["beta", null],
    ])
  })

  test("27: fleet samples stand without any list of agents", () => {
    const cards = hostCards(null, [{ host: "alpha-1", ...sample }], indexItems([]))
    expect(cards).toMatchObject([{ host: "alpha-1", readable: false, load: { cpu: "5 %" } }])
  })

  test("resources are read in numbers and words; what is missing is not measured, never 0", () => {
    const [host] = readAgents({ hosts: [{ host: "a", resources: { cores: amount, memory_gb: { used: null, allowed: 24, total: null }, disk_gb: { used: 400 } } }] }).hosts
    expect(meters(host!.resources!)).toEqual([
      { label: "Cores", text: "3.5 of 6 cores, machine has 12", compact: "3.5 of 6 cores", allowed: 6, share: 3.5 / 6 },
      { label: "Memory", text: "use not measured, 24 GB memory allowed, machine size not measured", compact: "use not measured, 24 GB memory allowed", allowed: 24, share: null },
      { label: "Disk", text: "400 GiB disk used, allowance not measured, machine size not measured", compact: "400 GB disk used, allowance not measured", allowed: null, share: null },
      { label: "Places", text: "not measured", compact: "not measured", allowed: null, share: null },
    ])
    expect(readAgents({ hosts: [{ host: "a" }] }).hosts[0]!.resources).toBeNull()
  })
})

test("19: the gate's allowlist frees only TypeScript below ui/", () => {
  const lines = readFileSync(new URL("../../../tools/new_code_allowlist.txt", import.meta.url), "utf8").split("\n")
  const patterns = lines.filter((l) => l.startsWith("ui/")).map((l) => l.split("|")[0]!.trim())
  // As the gate reads a glob: `**` any number of parts, `*` anything within one.
  const expression = (glob: string) =>
    new RegExp(`^${glob.split("/").map((part) => (part === "**" ? "(?:[^/]+/)*" : `${part.replaceAll(".", "\\.").replaceAll("*", "[^/]*")}/`)).join("")}$`)
  const freed = (path: string) => patterns.some((p) => expression(p).test(`${path}/`))
  for (const path of ["ui/src/App.tsx", "ui/src/model/view.ts", "ui/tests/graph.spec.ts", "ui/vite.config.ts", "ui/playwright.config.ts"]) {
    expect(freed(path), path).toBe(true)
  }
  for (const path of ["ui/run.sh", "ui/src/tool.sh", "ui/src/tool.js", "ui/tests/x.mjs", "ui/other.ts", "ui/x.py"]) {
    expect(freed(path), path).toBe(false)
  }
})
