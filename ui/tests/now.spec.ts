import type { Locator, Page } from "@playwright/test"
import { item, plan, stamp } from "./support/fixtures.ts"
import { expect, noSidewaysOverflow, openAgentRows, test, touchTargets } from "./support/test.ts"

const items = [item("alpha", "BUILD-1", "claimed", "BUILD", [], { title: "Build the frame" })]

/** Match a run name in its first-line title, independently of its status and details. */
function runNamed(page: Page, name: string, scope: Page | Locator = page) {
  const titles = `[title=${JSON.stringify(name)}], [title^=${JSON.stringify(name + " · ")}]`
  return scope.getByTestId("run").filter({
    has: page.locator(`:scope > div:first-child > div:first-child > p:first-child:is(${titles})`),
  })
}

test("Now renders standstills from the granted data file", async ({ app, page }) => {
  if (page.viewportSize()?.width === 1440) await page.setViewportSize({ width: 1400, height: 900 })
  app.files["project-progress.json"] = {
    findings: [{ project: "demo<&>", cause: "No writer session", since: 1893588000 }],
    unread: Array.from({ length: 9 }, (_, i) => ({ project: "demo<&>", source: i ? `Source ${i}` : "Git commits" })),
    sources: [],
  }
  await app.open("#/now")
  const findings = page.getByRole("region", { name: "Project progress" })
  await expect(findings.locator('[data-finding="no_progress"]')).toHaveCount(1)
  await expect(findings).toContainText("demo<&>")
  await expect(findings.getByText("No writer session", { exact: false })).toBeHidden()
  await expect(findings.getByText("9 sources could not be read", { exact: true })).toBeVisible()
  await expect(findings.locator("li").filter({ visible: true })).toHaveCount(0)
  await findings.getByText("9 sources could not be read", { exact: true }).click()
  await expect(findings.locator("li").filter({ visible: true })).toHaveCount(9)
  await findings.getByText("demo<&>", { exact: true }).click()
  await expect(findings).toContainText("No writer session")
  await expect(findings.locator("time")).toHaveAttribute("datetime", new Date(1893588000_000).toISOString())
  await expect(findings).toContainText("Git commits for demo<&> could not be read")
  await noSidewaysOverflow(page)
})

test("Now distinguishes absent project progress from unreadable data", async ({ app, page }) => {
  await expect(page.getByRole("region", { name: "Project progress" })).toHaveCount(0)
  const response = page.waitForResponse("**/project-progress.json")
  await app.open("#/now")
  expect((await response).status()).toBe(404)
  await expect(page.getByText("Project progress could not be read.")).toHaveCount(0)
  app.files["project-progress.json"] = { findings: null }
  await page.reload()
  await expect(page.getByText("Project progress could not be read.")).toBeVisible()
})

// As `pg-spawnd agents-view --publish` writes hosts and their rows.
const row = (host: string, over: Record<string, unknown>) => ({
  host,
  name: null,
  runtime: null,
  model: null,
  state: null,
  item: null,
  age_s: null,
  project: null,
  collected_at: stamp(120),
  stale: false,
  ...over,
})
const host = (name: string, over: Record<string, unknown> = {}) => ({
  host: name,
  readable: true,
  reason: null,
  agents: [] as unknown[],
  failed_sources: [] as unknown[],
  collected_at: stamp(30),
  stale: false,
  ...over,
})
const agents = () => ({
  generated_at: stamp(60),
  hosts: [
    host("host-one", {
      collected_at: stamp(120),
      failed_sources: [{ source: "sessions", reason: "unreadable" }],
      agents: [
        row("host-one", { name: "w1", runtime: "claude", model: "model-a", item: "alpha:BUILD-1", project: "alpha", state: "working", age_s: 3700.4 }),
        row("host-one", { name: "w2", runtime: "spawner-run", model: "model-with-a-very-long-name/that-goes-on-and-on-and-on", state: "blocked", age_s: 5.2 }),
      ],
    }),
    host("host-two", { readable: false, reason: "not_collected", collected_at: stamp(3 * 3600 + 60), stale: true }),
    host("host-three"),
  ],
})

const fleet = { hosts: [{ host_id: "host-one", sample: { cpu_percent: 40, ram_available_bytes: 12e9, disk_free_bytes: 2e11 } }] }

test("WEB-NEXT-NOW: one card per host with its runs, load and failed sources", async ({ app, page }) => {
  app.files = { "plan.json": plan(items, { fleet }), "agents.json": agents() }
  await app.open("#/now")
  const cards = page.getByTestId("host-card")
  await expect(cards).toHaveCount(3)
  const one = cards.filter({ has: page.getByRole("heading", { name: "host-one" }) })
  await expect(one.getByTestId("run")).toHaveCount(2)
  await expect(one.getByText("2 agents", { exact: true })).toBeVisible()
  await expect(one.getByTestId("run").filter({ visible: true })).toHaveCount(0)
  await openAgentRows(page)
  const run = one.getByTestId("run").filter({ hasText: "model-a" }).filter({ hasText: "BUILD-1" })
  await expect(run).toContainText("Claude session")
  await expect(run).toContainText("Build the frame")
  await expect(run).toContainText("1 h 1 min")
  await expect(run).toContainText("Working")
  await expect(one.getByTestId("load")).toContainText("40 %")
  await expect(one.getByTestId("load")).toContainText("11.18 GiB")
  await expect(one.getByTestId("load")).toContainText("186.26 GiB")
  await expect(one).toContainText("Not read: sessions")
  // The publisher names no last contact, so the card says nothing about one.
  await expect(one).toContainText("Last data 2 min old")
  await expect(one).not.toContainText("Last contact")
  const two = cards.filter({ has: page.getByRole("heading", { name: "host-two" }) })
  await expect(two).toContainText("Its agents have not been collected.")
  await expect(two).toContainText("Last data 3 h 1 min old")
  await expect(two.getByTestId("load")).toContainText("not measured")
  await expect(two.locator('[aria-label="Agents"]')).toHaveCount(0)
  await expect(cards.filter({ hasText: "host-three" }).locator('[aria-label="Agents"] > p')).toHaveText(["claude", "codex", "agy", "opencode"])
  await expect(cards.filter({ hasText: "host-three" }).getByText("0 agents", { exact: true })).toBeVisible()
  await noSidewaysOverflow(page)
  await touchTargets(page)

  await run.getByRole("link").click()
  await expect(page).toHaveURL(/#\/project\/alpha\?.*item=BUILD-1$/)
  await expect(page.getByTestId("details")).toContainText("Build the frame")
})

test("WEB-NEXT-NOW: a host with a source that was not read is not said to run nothing", async ({ app, page }) => {
  const failed_sources = [{ source: "sessions", reason: "denied" }]
  app.files = { "plan.json": plan(items), "agents.json": { generated_at: stamp(60), hosts: [host("host-one", { failed_sources })] } }
  await app.open("#/now")
  const card = page.getByTestId("host-card")
  await expect(card).toContainText("Not read: sessions. Reading a file or folder of it is not allowed.")
  await expect(card.getByText("0 agents", { exact: true })).toBeVisible()
  await expect(card.getByText("Agent list incomplete.", { exact: false })).toBeVisible()
  await expect(card.locator('[aria-label="Agents"] > p')).toHaveText(["claude", "codex", "agy", "opencode"])
  await expect(card.getByTestId("run")).toHaveCount(0)
})

test("WEB-NEXT-NOW: an older list in the plan that cannot be read is named, not called absent", async ({ app, page }) => {
  app.files = { "plan.json": plan(items, { agents_view: { hosts: null } }) }
  await app.open("#/now")
  await expect(page.locator("main")).toContainText("The list of agents in plan.json could not be read.")
  await expect(page.locator("main")).not.toContainText("No data about agents yet.")
})

test("a computer says the drive that limits its disk", async ({ app, page }) => {
  app.files = { "plan.json": plan(items), "agents.json": { generated_at: stamp(60), hosts: [host("host-one", { limited_by_drive: "D:" })] } }
  await app.open("#/now")
  await expect(page.getByTestId("host-card")).toContainText("Limited by drive D:")
})

test("WEB-NEXT-NOW: without agents.json the plan's older view is shown, without either a sentence", async ({ app, page }) => {
  const view = { generated_at: stamp(60), hosts: [{ host: "host-old", readable: false, reason: "unreadable", agents: [] }] }
  app.files = { "plan.json": plan(items, { agents_view: view }) }
  await app.open("#/now")
  await expect(page.getByTestId("host-card")).toContainText("Its agents are not known in full; the exact reason is not given.")
  await expect(page.getByTestId("host-card")).toContainText("Age of its last data unknown")

  app.files = { "plan.json": plan(items) }
  await app.open("#/now")
  await page.reload()
  await expect(page.locator("main")).toContainText("No data about agents yet.")
})

test("WEB-NEXT-NOW: a broken agents.json is said, not shown as an error page", async ({ app, page }) => {
  app.files = { "plan.json": plan(items), "agents.json": "not json" }
  await app.open("#/now")
  await expect(page.locator("main")).toContainText("agents.json could not be read.")
})

test("WEB-NOW-EVERY-AGENT-KIND: an agent started by hand says so and its place is counted", async ({ app, page }) => {
  const resources = { cores: {}, memory_gb: {}, disk_gb: {}, places: { used: 2, allowed: 5 } }
  const agents = [
    row("host-one", { name: "codex-41", runtime: "codex", state: "running", age_s: 60, started_by: "hand", folder: "build" }),
    row("host-one", { name: "w1", runtime: "spawner-run", state: "running", age_s: 90, started_by: "spawner" }),
  ]
  app.files = { "plan.json": plan(items), "agents.json": { generated_at: stamp(60), hosts: [host("host-one", { agents, resources })] } }
  await app.open("#/now")
  const card = page.getByTestId("host-card")
  await openAgentRows(page)
  const hand = runNamed(page, "codex-41", card)
  await expect(hand).toContainText("Codex")
  await expect(hand).toContainText("Started by hand")
  await expect(hand).toContainText("Folder build")
  await expect(runNamed(page, "w1", card)).not.toContainText("by hand")
  await card.getByTestId("host-details").locator("summary").click()
  await expect(card.getByTestId("host-details")).toContainText("2 of 5 places, and 1 agent started by hand")
  await noSidewaysOverflow(page)
})

test("Now counts named coordinators by reported activity in every grouping", async ({ app, page }) => {
  const planning = "Sample planning coordinator"
  const web = "Sample web coordinator"
  const intake = "Sample intake coordinator"
  const queued = "Sample queued coordinator"
  const coordinator = { role: "coordinator", project: "alpha", item: "alpha:BUILD-1", age_s: 120 }
  const agents = [
    row("host-one", { ...coordinator, name: planning, runtime: "claude", state: "running" }),
    row("host-one", { ...coordinator, name: web, runtime: "codex", parent: planning, state: "unknown", wait: "owner" }),
    row("host-one", { ...coordinator, name: intake, runtime: "codex", state: "waiting", wait: "next_event" }),
    row("host-one", { ...coordinator, name: queued, runtime: "spawner-run", model: "gpt-6.2-sol",
      parent: planning, state: "unknown", wait: "place" }),
  ]
  app.files = { "plan.json": plan(items), "agents.json": { hosts: [host("host-one", { agents })] } }
  await app.open("#/now")
  const card = page.getByTestId("host-card")
  const grouping = page.getByRole("combobox", { name: "Group agents by" })
  const group = (name: string) => card.locator(`details[data-agent-group=${JSON.stringify(name)}]`)
  const summary = (name: string) => group(name).locator(":scope > summary")
  const counts = (name: string) => summary(name).locator("[title] .sr-only")
  const waiting = "2 waits"
  const unknown = "1 with unknown activity"

  await grouping.selectOption("type")
  await expect(counts("coordinator")).toHaveText(["1 running", waiting, unknown])
  await expect(summary("coordinator")).toHaveAccessibleName(/coordinator.*1 running.*2 waits.*1 with unknown activity/)
  await expect(card.getByText("4 agents", { exact: true })).toBeVisible()
  await expect(card.getByRole("img", { name: "An agent waits for the owner" })).toHaveCount(0)
  await openAgentRows(page)
  await expect(runNamed(page, planning).locator("p[title]").nth(1)).toHaveText("Running · age 2 min")
  const unknownRun = runNamed(page, web)
  await expect(unknownRun.locator("p[title]").nth(1)).toHaveText("Unknown · age 2 min")
  await unknownRun.locator("summary").click()
  await expect(unknownRun.locator("details").getByText("Unknown · age 2 min", { exact: true })).toBeVisible()
  await expect(unknownRun).not.toContainText("Waits for")
  await expect(runNamed(page, intake).locator("p[title]").nth(1)).toHaveText("Waits for next event · age 2 min")
  const queuedRun = runNamed(page, queued)
  const queueAge = "Waits for a free place · age 2 min"
  await expect(queuedRun.locator("p[title]").nth(1)).toHaveText(queueAge)
  await queuedRun.locator("summary").click()
  await expect(queuedRun.locator("details").getByText(queueAge, { exact: true })).toBeVisible()
  await page.getByText("Who started whom (1)", { exact: true }).click()
  const nodes = page.getByTestId("tree").getByTestId("node")
  await expect(nodes).toHaveCount(3)
  await expect(nodes.first()).toContainText(planning)
  await expect(nodes.filter({ hasText: queued })).toContainText("Waits for a free place")
  await expect(nodes.filter({ hasText: web })).not.toContainText("Waits for")
  await noSidewaysOverflow(page)

  await grouping.selectOption("provider")
  await expect(summary("claude")).toHaveAccessibleName(/claude.*1 coordinator/)
  await expect(summary("codex")).toHaveAccessibleName(/codex.*2 waits.*1 with unknown activity/)
  await expect(counts("claude")).toHaveText(["1 coordinator"])
  await expect(counts("codex")).toHaveText([waiting, unknown])
  await openAgentRows(page)
  await expect(runNamed(page, planning, group("claude"))).toBeVisible()
  await expect(runNamed(page, web, group("codex"))).toBeVisible()
  await expect(runNamed(page, intake, group("codex"))).toBeVisible()
  await expect(runNamed(page, queued, group("codex"))).toBeVisible()
  await noSidewaysOverflow(page)

  for (const [mode, name] of [["project", "alpha"], ["all", "All"]] as const) {
    await grouping.selectOption(mode)
    await expect(counts(name)).toHaveText(["1 coordinator", waiting, unknown])
    await expect(group(name).getByTestId("run")).toHaveCount(4)
    await openAgentRows(page)
    await expect(runNamed(page, queued, group(name)).getByRole("link", { name: /BUILD-1.*Build the frame/ })).toBeVisible()
    await noSidewaysOverflow(page)
  }
  await expect(page.getByTitle("Run ages are as of this reading.")).toBeVisible()
})

test("WEB-NOW-EVERY-DISK: a computer with five disks lists them with their number", async ({ app, page }) => {
  const disk = (name: string, over: Record<string, unknown> = {}) => ({ name, used_gb: 400, free_gb: 550.5, total_gb: 1007, watched: false, reason: null, ...over })
  const unread = { used_gb: null, free_gb: null, total_gb: null, reason: "denied" }
  const disks = [disk("/", { watched: true }), disk("C:"), disk("D:"), disk("/mnt/a-very-long-mount-point-name/that-goes-on-and-on-and-on"), disk("H:", unread)]
  app.files = { "plan.json": plan(items), "agents.json": { generated_at: stamp(60), hosts: [host("host-one", { disks }), host("host-two")] } }
  await app.open("#/now")
  const card = page.getByTestId("host-card").filter({ has: page.getByRole("heading", { name: "host-one" }) })
  await expect(card).toContainText("5 disks")
  await expect(card.getByTestId("disk")).toHaveCount(5)
  await card.getByTestId("host-details").locator("summary").click()
  const rows = card.getByTestId("disk-detail")
  await expect(rows).toHaveCount(5)
  await expect(rows.nth(0)).toContainText("400 GiB used, 550.5 GiB free of 1,007 GiB")
  await expect(rows.nth(0)).toContainText("watched by admission")
  await expect(rows.nth(1)).not.toContainText("watched")
  await expect(rows.nth(4)).toContainText("Reading a file or folder of it is not allowed.")
  await expect(page.getByTestId("host-card").filter({ hasText: "host-two" }).getByTestId("disk")).toHaveCount(0)
  await noSidewaysOverflow(page)
})

test("Now keeps each compact storage amount in its own unit", async ({ app, page }) => {
  const disks = [
    { name: "/", used_gb: 26.6, total_gb: 2010 },
    { name: "D:", used_gb: 861, total_gb: 1007 },
  ]
  const resources = { memory_gb: { used: 192, allowed: 246 } }
  app.files = { "plan.json": plan(items), "agents.json": { hosts: [host("host-one", { disks, resources })] } }
  await app.open("#/now")
  const load = page.getByTestId("load")
  for (const reading of ["26.6 GiB of 1.96 TiB", "861 of 1,007 GiB", "192 of 246 GiB"]) {
    await expect(load.getByText(reading, { exact: true })).toBeVisible()
  }
})

test("a phone agent row uses all available text space when there is no item", async ({ app, page }, info) => {
  test.skip(info.project.name !== "phone", "Phone layout")
  const agents = [row("host-one", { name: "web-ui-1328", runtime: "claude", model: "Sonnet", state: "running", age_s: 60, item: null })]
  app.files = { "plan.json": plan(items), "agents.json": { hosts: [host("host-one", { agents })] } }
  await app.open("#/now")
  await openAgentRows(page)
  const name = page.getByTestId("run").locator('p[title]').first()
  await expect(name).toBeVisible()
  expect(await name.evaluate((line) => line.scrollWidth <= line.clientWidth)).toBe(true)
})

test("WEB-NEXT-NOW: a run gives its role and last sign of life, a silent one is marked, kept ones are old", async ({ app, page }) => {
  const kept = row("host-two", { name: "kept", role: "implement", quiet: true })
  app.files = {
    "plan.json": plan(items),
    "agents.json": {
      generated_at: stamp(60),
      hosts: [
        host("host-one", {
          agents: [
            row("host-one", { name: "silent", role: "implement", sign_s: 1800, quiet: true }),
            row("host-one", { name: "lively", role: "review", sign_s: 120, quiet: false }),
            row("host-one", { name: "mute", runtime: "codex" }),
          ],
        }),
        host("host-two", { readable: false, reason: "timeout", collected_at: stamp(3 * 3600), last_contact_at: stamp(3 * 3600), agents: [kept] }),
      ],
    },
  }
  await app.open("#/now")
  await openAgentRows(page)
  const run = (name: string) => runNamed(page, name)
  const unread = page.getByTestId("host-card").filter({ has: page.getByRole("heading", { name: "host-two" }) })
  await expect(unread.locator('[aria-label="Agents"]')).toHaveCount(0)
  await expect(run("silent")).toContainText("implement")
  await expect(run("silent").getByTestId("quiet")).toHaveText("No sign of life for 30 min")
  await expect(run("lively")).toContainText("review")
  await expect(run("lively")).toContainText("sign of life 2 min before")
  await expect(run("lively").getByTestId("quiet")).toHaveCount(0)
  await expect(run("mute")).not.toContainText("sign of life")
  await expect(run("silent").getByTestId("old")).toHaveCount(0)
  await expect(run("kept").getByTestId("old")).toHaveText("Old: last known before the computer stopped answering")
  await expect(run("kept")).toContainText("Silent · Old: last known before the computer stopped answering")
  await noSidewaysOverflow(page)
})

test("WEB-NOW-TREE-AND-WAIT-REASON: the page draws who started whom across computers and why each waits", async ({ app, page }) => {
  app.files = {
    "plan.json": plan(items),
    "agents.json": {
      generated_at: stamp(60),
      hosts: [
        host("host-one", { agents: [row("host-one", { name: "lane-lead", wait: "agents" })] }),
        host("host-two", {
          agents: [
            row("host-two", { name: "lane-writer", parent: "lane-lead", wait: "tests" }),
            row("host-two", { name: "lane-left", parent: "lane-gone", wait: "owner" }),
            row("host-two", { name: "lane-alone" }),
          ],
        }),
      ],
    },
  }
  await app.open("#/now")
  const treeSummary = page.getByText(/Who started whom \(2\)/)
  await expect(page.getByTestId("tree").filter({ visible: true })).toHaveCount(0)
  await treeSummary.click()
  const trees = page.getByTestId("tree")
  await expect(trees).toHaveCount(2)
  const led = trees.filter({ hasText: "lane-lead" })
  await expect(led.getByTestId("node")).toHaveCount(2)
  await expect(led.getByTestId("node").nth(1)).toContainText("lane-writer")
  await expect(led.getByTestId("node").nth(1)).toContainText("host-two")
  await expect(led.getByTestId("node").nth(1)).toContainText("Waits for tests")
  const ended = trees.filter({ hasText: "lane-gone" })
  await expect(ended.getByTestId("node").nth(0)).toContainText("no longer running")
  await expect(ended.getByTestId("node").nth(1)).toContainText("Waits for an answer of the owner")
  await openAgentRows(page)
  const run = (name: string) => runNamed(page, name)
  await expect(run("lane-writer")).toContainText("Parent: lane-lead")
  await expect(run("lane-writer")).toContainText("Waits for tests")
  await expect(run("lane-alone")).not.toContainText("Parent:")
  await expect(run("lane-alone")).not.toContainText("Waits for")
  await noSidewaysOverflow(page)
})

test("a readable and empty progress file adds no notice", async ({ app, page }) => {
  app.files["project-progress.json"] = { findings: [], unread: [], sources: [] }
  const finished = page.waitForResponse("**/project-progress.json")
  await app.open("#/now")
  await finished
  await expect(page.getByRole("region", { name: "Project progress" })).toHaveCount(0)
})
