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
  const items = page.getByRole("region", { name: /^Items done/ }).getByRole("img")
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
    await expect(section.getByRole("img").locator("path")).toHaveCount(2)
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
  await expect(page.getByRole("region", { name: /Tokens/ }).getByRole("img").locator("path")).toHaveCount(1)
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
  await expect(old.getByRole("img")).toHaveCount(1)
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
  await expect(old).toHaveCount(0)
  await expect(hourly.getByRole("img").locator("path")).toHaveCount(1)
  await reloadOwn()
  await noSidewaysOverflow(page)

  async function reloadOwn() {
    await page.reload()
    await expect(page.getByRole("button", { name: "Own", exact: true })).toHaveAttribute("aria-pressed", "true")
    await expect(page.getByLabel("From (UTC)")).toHaveValue(plus(60))
    await expect(page.getByLabel("To (UTC)")).toHaveValue(plus(180))
  }
})
