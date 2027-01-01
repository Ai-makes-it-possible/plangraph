import { readFile } from "node:fs/promises"
import { expect, noSidewaysOverflow, test } from "./support/test.ts"

const DAY = 86400
const today = 1798156800
const charts = [
  ["merged", "Merged pull requests", 2],
  ["merge_time", "Time to merge", 720],
  ["items", "Items done", 4],
  ["duration", "Start to merge", 60],
  ["rounds", "Review rounds", 3],
  ["ci", "CI minutes", 19],
  ["tokens", "Tokens", 80],
  ["cpu", "Processor load", 4],
  ["memory", "Memory used", 10],
  ["disk", "Disk used", 70],
  ["writers", "Writers at work", 3],
] as const

test("address filters can be cleared after their telemetry source fails", async ({ app, page }) => {
  app.files["telemetry.json"] = {
    today,
    charts: [
      { id: "tokens", title: "Tokens", unit: "tokens", source: "Writers", reason: "Source unavailable.", series: [] },
      { id: "items", title: "Items done", unit: "items", source: "Keeper",
        series: [{ values: [{ at: today, value: 4, samples: 1 }] }] },
    ],
  }
  const filters = [["Project", "harbour"], ["Computer", "node-one"], ["Model", "model-one"]] as const
  const items = page.getByRole("region", { name: /^Items done/ }).getByText("4 · today so far", { exact: true })
  for (const [name, value] of filters) {
    const key = name.toLowerCase()
    await app.open(`#/telemetry?range=30&${key}=${value}`)
    await expect(page.getByText("2 charts without data", { exact: true })).toBeVisible()
    const filter = page.getByRole("combobox", { name, exact: true })
    await expect(filter).toBeVisible()
    await expect(filter).toHaveValue(value)
    await filter.selectOption({ label: "All" })
    await expect(page).toHaveURL(/#\/telemetry\?range=30$/)
    await expect(items).toBeVisible()
    await expect(filter).toHaveCount(0)
  }

  delete app.files["telemetry.json"]
  await app.open("#/telemetry?project=harbour&computer=node-one&model=model-one")
  await page.reload()
  await expect(page.getByText("The publication could not be read.", { exact: false })).toBeVisible()
  for (const [name, value] of filters) {
    const filter = page.getByRole("combobox", { name, exact: true })
    await expect(filter).toHaveValue(value)
    await filter.selectOption({ label: "All" })
  }
  await expect(page).toHaveURL(/#\/telemetry$/)
})

test("Telemetry reads on entry and gives data, gaps, missing states and CSV for every chart", async ({ app, page }) => {
  app.files["telemetry.json"] = {
    today,
    charts: charts.map(([id, title, value]) => ({
      id, title, unit: "units", source: "Source fixture", through: today, missing: "Fixture coverage has gaps.",
      series: [{
        project: "harbour", computer: "Fixture node", model: "model-one",
        values: [{ at: today - 2 * DAY, value, samples: 1 }, { at: today, value, samples: 2 }],
      }],
    })),
  }
  const reads: string[] = []
  page.on("request", (request) => {
    if (request.url().endsWith("/telemetry.json")) reads.push(request.url())
  })
  await app.open()
  await expect(page.getByTestId("project-row").first()).toBeVisible()
  expect(reads).toEqual([])
  await page.getByRole("link", { name: "Telemetry", exact: true }).filter({ visible: true }).click()
  const titleRow = page.getByRole("heading", { name: "Telemetry", exact: true }).locator("..")
  await expect(titleRow.getByRole("group", { name: "Time range" })).toBeVisible()
  for (const [, title, value] of charts) {
    const section = page.getByRole("region", { name: new RegExp(title) })
    await section.getByLabel(`About ${title}`).click()
    await expect(section.getByText(/Source fixture · Last observation/)).toBeVisible()
    await expect(section.getByText("Fixture coverage has gaps.")).toBeVisible()
    await section.getByLabel(`About ${title}`).click()
    const paths = section.getByRole("img").locator("path")
    await expect(paths).toHaveCount(2)
    expect(await paths.evaluateAll((lines) => lines.every((line) => getComputedStyle(line).stroke !==
      getComputedStyle(line.closest("section")!).color))).toBe(true)
    const button = section.getByRole("button", { name: `Export ${title}` })
    await button.click()
    const dialog = page.getByRole("dialog")
    const table = dialog.getByRole("table")
    await expect(table.getByRole("cell", { name: String(value), exact: true }).first()).toBeVisible()
    await expect(table.getByRole("cell", { name: "Missing", exact: true }).first()).toBeVisible()
    const file = page.waitForEvent("download")
    await dialog.getByRole("button", { name: "Download", exact: true }).click()
    const csv = await readFile(await (await file).path(), "utf8")
    expect(csv).toContain(`,${value},2\r\n`)
    expect(csv).toContain(',,"Fixture node · harbour · model-one",,\r\n')
    await page.keyboard.press("Escape")
    await expect(dialog).toBeHidden()
    await expect(button).toBeFocused()
  }
  expect(reads).toHaveLength(1)
  await titleRow.getByRole("button", { name: "24 h" }).click()
  const tokens = page.getByRole("region", { name: /Tokens/ })
  await expect(tokens.getByRole("img")).toHaveCount(0)
  await expect(tokens.getByText("One reading so far. Choose 7 days for a line.", { exact: true })).toBeVisible()
  await expect(tokens.getByText("80 · today so far", { exact: true })).toBeVisible()
  await titleRow.getByRole("button", { name: "30 days" }).click()
  await page.getByRole("combobox", { name: "Computer", exact: true }).selectOption("Fixture node")
  await page.getByRole("combobox", { name: "Project", exact: true }).selectOption("harbour")
  await page.getByRole("combobox", { name: "Model", exact: true }).selectOption("model-one")
  for (const group of ["computer", "project", "kind"]) {
    await page.getByRole("combobox", { name: "Group by" }).selectOption(group)
    await expect(page.getByRole("img", { name: /^(?!Pages)/ }).filter({ has: page.locator("path[stroke]") })).toHaveCount(charts.length)
  }
  await page.reload()
  await expect(titleRow.getByRole("button", { name: "30 days" })).toHaveAttribute("aria-pressed", "true")
  await expect(page.getByRole("combobox", { name: "Group by" })).toHaveValue("kind")
  for (const [name, value] of [["Computer", "Fixture node"], ["Project", "harbour"], ["Model", "model-one"]]) {
    await expect(page.getByRole("combobox", { name, exact: true })).toHaveValue(value!)
  }
  await noSidewaysOverflow(page)

  app.files["telemetry.json"] = {
    today,
    charts: charts.map(([id, title]) => ({
      id, title, unit: "units", source: "Source fixture",
      missing: id === "items" ? "The collector is not running on the controller." : "Store unreadable.", series: [],
    })),
  }
  await page.reload()
  await page.getByText("11 charts without data", { exact: true }).click()
  for (const [id, title] of charts) {
    const section = page.getByRole("region", { name: title, exact: true })
    const reason = id === "items" ? "The collector is not running on the controller." : "Store unreadable."
    await expect(section.getByText(reason, { exact: false })).toBeVisible()
    await expect(section.getByText("No project, computer, model breakdown", { exact: false })).toBeVisible()
    await expect(section.getByRole("img")).toHaveCount(0)
  }
})

test("Telemetry names missing sources and exports the selected hourly rows", async ({ app, page }) => {
  const chart = { unit: "units", source: "Source fixture", missing: "Fixture coverage has gaps.", series: [] }
  app.files["telemetry.json"] = {
    today,
    charts: [
      { ...chart, id: "duration", title: "Start to merge", reason: "Writer records: no source set." },
      {
        ...chart, id: "tokens", title: "Tokens", through: today, reason: "Writer records: last record of 2026-12-22.",
        series: [{ values: [{ at: today, value: 80, samples: 1 }] }],
      },
      {
        ...chart, id: "writers", title: "Writers at work", average: true, step: 3600, through: today + 7200,
        series: [{ computer: "Fixture node", values: [{ at: today, value: 2, samples: 12 }, { at: today + 7200, value: 1, samples: 1 }] }],
      },
    ],
  }
  await app.open("#/telemetry")
  await page.getByText("1 chart without data", { exact: true }).click()
  const empty = page.getByRole("region", { name: /Start to merge/ })
  await expect(empty.getByText("Writer records: no source set.")).toBeVisible()
  await expect(empty.getByRole("img")).toHaveCount(0)
  await expect(empty.getByRole("button", { name: /Export/ })).toHaveCount(0)
  await expect(empty.getByText("No data in this span.")).toHaveCount(0)
  const old = page.getByRole("region", { name: /Tokens/ })
  await expect(old.getByText("Writer records: last record of 2026-12-22.")).toBeVisible()
  await expect(old.getByRole("img")).toHaveCount(0)
  await expect(old.getByText("80 · today so far", { exact: true })).toBeVisible()
  const hourly = page.getByRole("region", { name: /Writers at work/ })
  await hourly.getByRole("button", { name: "Export Writers at work" }).click()
  const modal = page.getByRole("dialog")
  await expect(modal.getByRole("columnheader", { name: "UTC hour" })).toBeVisible()
  await expect(modal.getByRole("cell", { name: "Missing", exact: true }).first()).toBeVisible()
  const previous = new Date(today * 1000).toISOString().slice(0, 16)
  const from = modal.getByLabel("From (UTC)")
  const to = modal.getByLabel("To (UTC)")
  const download = modal.getByRole("button", { name: "Download", exact: true })
  const plus = (minutes: number) => new Date((today + minutes * 60) * 1000).toISOString().slice(0, 16)
  await from.fill(plus(120))
  await to.fill(previous)
  await expect(download).toBeDisabled()
  await expect(modal.getByRole("status")).toHaveText("Enter an end after the start.")
  await from.fill(plus(10))
  await to.fill(plus(20))
  await expect(download).toBeDisabled()
  await expect(modal.getByRole("status")).toHaveText("No rows in this range.")
  await from.fill(previous)
  await to.fill(plus(120))
  await expect(modal.getByRole("status")).toHaveText("2 rows")
  await modal.getByLabel("Format").selectOption("json")
  const file = page.waitForEvent("download")
  await download.click()
  const downloaded = await file
  expect(downloaded.suggestedFilename()).toMatch(/^telemetry-writers-.*\.json$/)
  expect(JSON.parse(await readFile(await downloaded.path(), "utf8")).map((row: { value: number | null }) => row.value)).toEqual([2, null])
  await page.keyboard.press("Escape")
  await page.getByRole("button", { name: "Own", exact: true }).click()
  await page.getByLabel("From (UTC)").fill(plus(60))
  await page.getByLabel("To (UTC)").fill(plus(180))
  await expect(page.getByRole("button", { name: "Export Tokens", exact: true })).toHaveCount(0)
  await expect(hourly.getByRole("img")).toHaveCount(0)
  await expect(hourly.getByText("1", { exact: true })).toBeVisible()
  const missingTokens = page.getByRole("region", { name: "Tokens", exact: true })
  await expect(missingTokens.getByText("Writer records: last record of 2026-12-22.")).toBeVisible()
  await reloadOwn()
  await noSidewaysOverflow(page)

  async function reloadOwn() {
    await page.reload()
    await expect(page.getByRole("button", { name: "Own", exact: true })).toHaveAttribute("aria-pressed", "true")
    await expect(page.getByLabel("From (UTC)")).toHaveValue(plus(60))
    await expect(page.getByLabel("To (UTC)")).toHaveValue(plus(180))
  }
})

test("24-hour telemetry puts compact cards before plots at their own height", async ({ app, page }) => {
  const names = ["Writers at work", "Items done", "Tokens", "Time to merge"] as const
  const chart = (id: string, title: string, plotted = false) => ({
    id, title, unit: "units", source: "Fixture", through: today + 7200, step: plotted ? 3600 : DAY,
    series: [{ values: [{ at: today, value: 2, samples: 1 },
      ...(plotted ? [{ at: today + 7200, value: 3, samples: 1 }] : [])] }],
  })
  app.files["telemetry.json"] = {
    today, charts: [chart("writers", names[0], true), chart("items", names[1]), chart("tokens", names[2]), chart("merge_time", names[3])],
  }
  await app.open("#/telemetry?range=1")
  const cards = page.getByRole("region").filter({ has: page.getByRole("button", { name: /^Export / }) })
  await expect(cards.getByRole("heading")).toHaveText([...names.slice(1), names[0]].map((name) => `${name} · units`))
  const boxes = await Promise.all((await cards.all()).map((entry) => entry.boundingBox()))
  for (const box of boxes.slice(0, 3)) expect(box!.y + box!.height).toBeLessThanOrEqual(boxes[3]!.y)
  if (page.viewportSize()!.width >= 700) expect(boxes.slice(0, 3).map((box) => box!.y)).toEqual(Array(3).fill(boxes[0]!.y))
})

test("writer axes end at publication in both longer ranges and by computer", async ({ app, page }) => {
  app.files["telemetry.json"] = {
    today, generated_at: today + 16 * 3600 + 600,
    charts: [{
      id: "writers", title: "Writers at work", unit: "writers", source: "Fixture", step: 3600, through: today + 16 * 3600,
      series: [{ computer: "Fixture node", values: [{ at: today, value: 2, samples: 1 }, { at: today + 16 * 3600, value: 3, samples: 1 }] }],
    }],
  }
  for (const group of ["kind", "computer"]) {
    for (const range of ["7", "30"]) {
      await app.open(`#/telemetry?range=${range}&group=${group}`)
      const writers = page.getByRole("region", { name: /^Writers at work/ })
      await expect(writers.getByRole("img")).toBeVisible()
      await expect(writers.locator("time").last()).toHaveText(/16:10 UTC$/)
    }
  }
})

test("short resource ranges use and export the same five-minute readings", async ({ app, page }) => {
  const name = "Fixture node"
  const step = 300
  app.files["agents.json"] = { hosts: [{ host: name, disks: [{ name: "/sample", total_gb: 1500 }] }] }
  app.files["telemetry.json"] = { today, charts: charts.filter(([id]) => ["cpu", "memory", "disk"].includes(id)).map(([id, title, value]) => ({
    id, title, source: "Fixture daily", unit: id === "cpu" ? "cores" : "GiB",
    series: [{ computer: name, label: id === "disk" ? `${name} · Disk 1` : null, values: [{ at: today, value, samples: 1 }] }],
  })) }
  app.files["resource-history.json"] = { start: today, step, hosts: [
    { index: 0, host: name, cpu: [3, null, 5], memory: [1007, null, 2010], disks: [{ index: 0, values: [1350, null, 1380] }] },
  ] }
  let reads = 0
  page.on("request", (request) => { if (request.url().endsWith("/resource-history.json")) reads++ })
  await app.open("#/telemetry")
  const disk = page.getByRole("region", { name: /^Disk used/ })
  await expect(disk.getByText("One reading so far.", { exact: true })).toBeVisible()
  expect(reads).toBe(0)
  await page.getByRole("button", { name: "24 h" }).click()
  await expect(disk.getByText("92 % · 1.35 of 1.46 TiB", { exact: true })).toBeVisible()
  for (const title of ["Processor load", "Memory used", "Disk used"]) {
    await expect(page.getByRole("region", { name: new RegExp(`^${title}`) }).getByRole("img").locator("path")).toHaveCount(2)
  }
  const memory = page.getByRole("region", { name: /^Memory used/ })
  await expect(memory.getByRole("heading")).toHaveText("Memory used")
  await expect(disk.getByRole("heading")).toHaveText("Disk used")
  await expect(memory.getByText("1.96 TiB", { exact: true }).first()).toBeVisible()
  const plot = memory.getByRole("img")
  await plot.focus()
  await plot.press("Home")
  await expect(memory.locator('[aria-live="polite"]')).toContainText("1,007 GiB")
  await plot.press("End")
  await expect(memory.locator('[aria-live="polite"]')).toContainText("1.96 TiB")
  await disk.getByRole("button", { name: "Export Disk used" }).click()
  const modal = page.getByRole("dialog")
  await expect(modal.getByRole("columnheader", { name: "Value (GiB)" })).toBeVisible()
  await expect(modal.getByText(/one value per 5 minutes/)).toBeVisible()
  await expect(modal.getByText("Fixture node · /sample", { exact: true }).first()).toBeVisible()
  const file = page.waitForEvent("download")
  await modal.getByRole("button", { name: "Download", exact: true }).click()
  const csv = await readFile(await (await file).path(), "utf8")
  expect(csv).toMatch(/^minute_utc,end_utc_exclusive,series,value_gib,observations/)
  expect(csv).toContain(',"Fixture node · /sample",1380,1')
  expect(reads).toBe(1)
})

test("the 25th telemetry series repeats a style and the legend says so", async ({ app, page }) => {
  const values = [
    { at: today - 3 * DAY, value: 1, samples: 1 }, { at: today - 2 * DAY, value: 2, samples: 1 },
    { at: today, value: 2, samples: 1 },
  ]
  app.files["telemetry.json"] = { today, charts: [{
    id: "tokens", title: "Tokens", source: "Fixture", unit: "tokens",
    series: Array.from({ length: 25 }, (_, index) => ({ label: `Track ${index + 1}`, values })),
  }] }
  await app.open("#/telemetry")
  const legend = page.getByRole("group", { name: "Series" })
  await expect(legend.getByRole("button")).toHaveCount(25)
  await expect(legend.getByText("Line styles repeat.", { exact: true })).toBeVisible()
  const styles = (selector: string) => page.locator(selector).evaluateAll((paths) => paths.map((path) => {
    const { stroke, strokeDasharray, strokeLinecap } = getComputedStyle(path)
    return [stroke, strokeDasharray, strokeLinecap]
  }))
  const plotted = await styles('svg[role="img"] path[stroke]:not([data-trend-point])')
  expect(new Set(plotted.slice(0, 24).map((style) => style.join(" "))).size).toBe(24)
  expect(plotted[24]).toEqual(plotted[0])
  expect(plotted.filter(([, dash]) => dash !== "none").every(([, , cap]) => cap === "butt")).toBe(true)
  expect(await styles('[aria-label="Series"] svg line')).toEqual(plotted)
  const markers = (selector: string) => page.locator(`${selector} [data-trend-point]`).evaluateAll((paths) =>
    paths.map((path) => [getComputedStyle(path).stroke, path.getAttribute("d")]))
  const points = await markers('svg[role="img"]')
  expect(points).toHaveLength(25)
  expect(new Set(points.slice(0, 24).map((point) => point.join(" "))).size).toBe(24)
  expect(points[24]).toEqual(points[0])
  expect(await markers('[aria-label="Series"]')).toEqual(points)
})

test("a plot reads the selected mouse, touch and keyboard positions", async ({ app, page }, info) => {
  app.files["telemetry.json"] = { today, charts: [{
    id: "items", title: "Items done", unit: "items", source: "Keeper",
    series: [{ values: [{ at: today - DAY, value: 17, samples: 1 }, { at: today, value: 29, samples: 1 }] }],
  }] }
  await app.open("#/telemetry")
  const plot = page.getByRole("img", { name: "Items done", exact: true })
  const readout = plot.locator("..").locator('[aria-live="polite"]')
  const { width, height } = (await plot.boundingBox())!
  const position = { x: Math.floor(width * 0.95), y: Math.floor(height / 2) }
  if (info.project.name === "phone") {
    await plot.tap({ position })
    await expect(readout).toHaveText(/UTC · Items done 29$/)
    await plot.tap({ position: { ...position, x: 4 } })
    await expect(readout).toHaveText(/UTC · Items done 17$/)
  } else {
    await plot.click({ position })
    await expect(readout).toHaveText(/UTC · Items done 29$/)
    await page.mouse.move(0, 0)
    await expect(readout).toHaveText(/UTC · Items done 29$/)
  }

  const exportButton = page.getByRole("button", { name: "Export Items done" })
  await exportButton.focus()
  await expect(readout).toBeEmpty()
  await page.keyboard.press("Tab")
  await expect(plot).toBeFocused()
  await expect(readout).toHaveText(/UTC · Items done 17$/)
  await page.keyboard.press("ArrowRight")
  await expect(readout).toHaveText(/UTC · Items done 29$/)
})

test("disk plots separate computers and capacity scales and retain ordinal styles", async ({ app, page }) => {
  const hosts = [
    { host: "Alder", disks: [{ name: "Bench", total_gb: 100 }, { name: "Shelf" }] },
    { host: "Birch", disks: [{ name: "Tray", total_gb: 200 }] },
  ]
  app.files["agents.json"] = { hosts }
  const values = [{ at: today - DAY, value: 20, samples: 1 }, { at: today, value: 30, samples: 1 }]
  app.files["telemetry.json"] = { today, charts: [{
    id: "disk", title: "Disk used", source: "Fixture", unit: "GiB",
    series: hosts.flatMap(({ host, disks }) => disks.map((_, index) => ({
      computer: host, label: `${host} · Disk ${index + 1}`, values,
    }))).reverse(),
  }] }
  await app.open("#/telemetry")
  const card = page.getByRole("region", { name: "Disk used", exact: true })
  await expect(card.getByRole("img", { name: "Disk used · Alder", exact: true })).toHaveCount(2)
  await expect(card.getByRole("img", { name: "Disk used · Birch", exact: true })).toHaveCount(1)
  for (const [name, axis, kind] of [["Shelf", "30 GiB", "disk-1"], ["Bench", "100 %", "disk-0"], ["Tray", "100 %", "disk-0"]]) {
    const legend = card.getByRole("group", { name: "Series" }).filter({ has: page.getByRole("button", { name: new RegExp(`^${name} `) }) })
    await expect(legend.getByRole("button")).toHaveCount(1)
    const plotGroup = legend.locator("..")
    await expect(plotGroup.getByLabel("Value axis").locator("span").first()).toHaveText(axis!)
    await expect(legend.locator("svg[data-kind]")).toHaveAttribute("data-kind", kind!)
    const line = plotGroup.getByRole("img").locator("path[stroke]")
    await expect(line).toHaveCount(1)
    expect(await line.evaluate((node) => getComputedStyle(node).stroke)).toBe(
      await legend.locator("svg line").evaluate((node) => getComputedStyle(node).stroke))
  }
})
