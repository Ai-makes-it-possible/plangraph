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
  await expect(page.getByRole("heading", { name: "Telemetry", exact: true })).toBeVisible()
  for (const [id, title, value] of charts) {
    const section = page.getByRole("region", { name: new RegExp(title) })
    await expect(section.getByText(/Source fixture · Last observation/)).toBeVisible()
    await expect(section.getByRole("img").locator("path")).toHaveCount(2)
    await section.getByText("Data table", { exact: true }).click()
    const table = section.getByRole("table")
    await expect(table.getByRole("cell", { name: String(value), exact: true }).first()).toBeVisible()
    await expect(table.getByRole("cell", { name: "Missing", exact: true }).first()).toBeVisible()
    const download = section.getByRole("link", { name: "Download CSV" })
    await expect(download).toHaveAttribute("download", `telemetry-${id}.csv`)
    const href = (await download.getAttribute("href"))!
    const csv = decodeURIComponent(href.slice(href.indexOf(",") + 1))
    expect(csv).toContain(`,${value},2\r\n`)
    expect(csv).toMatch(/,,"(?:Fixture node)?",,\r\n/)
  }
  expect(reads).toHaveLength(1)
  await page.getByRole("combobox", { name: "Span" }).selectOption("1")
  await expect(page.getByRole("region", { name: /Tokens/ }).getByRole("img").locator("path")).toHaveCount(1)
  await page.getByRole("combobox", { name: "Span" }).selectOption("30")
  await page.getByRole("combobox", { name: "Computer" }).selectOption("Fixture node")
  await page.getByRole("combobox", { name: "Project" }).selectOption("harbour")
  await page.getByRole("combobox", { name: "Model" }).selectOption("model-one")
  await noSidewaysOverflow(page)

  app.files["telemetry.json"] = {
    today,
    charts: charts.map(([id, title]) => ({
      id, title, unit: "units", source: "Source fixture",
      missing: id === "items" ? "The collector is not running on the controller." : "Store unreadable.", series: [],
    })),
  }
  await page.reload()
  for (const [id, title] of charts) {
    const section = page.getByRole("region", { name: new RegExp(title) })
    const reason = id === "items" ? "The collector is not running on the controller." : "Store unreadable."
    await expect(section.getByText(`No data in this span. ${reason}`)).toBeVisible()
    await expect(section.getByRole("img")).toHaveCount(0)
  }
})

test("Telemetry names the missing source in place of an empty chart and beside old data", async ({ app, page }) => {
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
  const empty = page.getByRole("region", { name: /Start to merge/ })
  await expect(empty.getByText("Writer records: no source set.")).toBeVisible()
  await expect(empty.getByRole("img")).toHaveCount(0)
  await expect(empty.getByText("Data table", { exact: true })).toHaveCount(0)
  await expect(empty.getByText("No data in this span.")).toHaveCount(0)
  const old = page.getByRole("region", { name: /Tokens/ })
  await expect(old.getByText("Writer records: last record of 2026-12-22.")).toBeVisible()
  await expect(old.getByRole("img")).toHaveCount(1)
  const hourly = page.getByRole("region", { name: /Writers at work/ })
  await hourly.getByText("Data table", { exact: true }).click()
  await expect(hourly.getByRole("columnheader", { name: "UTC hour" })).toBeVisible()
  await expect(hourly.getByRole("cell", { name: "Missing", exact: true }).first()).toBeVisible()
  await noSidewaysOverflow(page)
})
