import { plan } from "./support/fixtures.ts"
import { Stub } from "./support/owner.ts"
import { expect, noSidewaysOverflow, test } from "./support/test.ts"

const at = 1_800_000_000
const names = ["pick", "admission", "write", "review", "land", "install", "close", "shown"]
const proof = "https://github.com/example/sample/pull/42"

/** Build the same eight-step data contract that the release serves. */
function batch(id: string, state = "done") {
  return {
    id, computer: "fixture-node", items: ["sample:BUILD"], updated_at: at - 15,
    steps: names.map((step, i) => ({
      step, state: i === 3 ? state : i === 4 && state !== "done" ? "missing" : "done",
      at: i === 4 && state !== "done" ? null : at - 7 + i,
      reason: i === 3 && state !== "done" ? (state === "waiting" ? "timeout" : "Checks failed") : null,
      link: i === 4 && state === "done" ? proof : null,
    })),
  }
}

test("Now shows a finished batch with all eight times and a proof link", async ({ app, page }) => {
  app.files = {
    "plan.json": plan([]), "agents.json": { hosts: [] },
    "batches.json": { schema: 1, generated_at: at, batches: [batch("finished")] },
  }
  await app.open("#/now")
  const row = page.getByRole("article", { name: "finished" })
  await expect(row).toContainText("fixture-node")
  await expect(row.locator("time")).toHaveCount(8)
  await expect(row.getByRole("link", { name: "Land proof" })).toHaveAttribute("href", proof)
  await noSidewaysOverflow(page)
})

test("Now shows a waiting batch before a finished batch and names its reason", async ({ app, page }) => {
  app.files = {
    "plan.json": plan([]), "agents.json": { hosts: [] },
    "batches.json": { schema: 1, generated_at: at, batches: [batch("waiting", "waiting"), batch("finished")] },
  }
  await app.open("#/now")
  const section = page.getByRole("region", { name: "Batches" })
  await expect(section.getByRole("article").first()).toHaveAccessibleName("waiting")
  const row = section.getByRole("article", { name: "waiting" })
  await expect(row.getByText("Waiting", { exact: true })).toBeVisible()
  await expect(row.getByText("Missing", { exact: true })).toBeVisible()
  await expect(row.getByText("No result came in time.")).toBeVisible()
})

test("Now shows a broken batch and its reason on a narrow screen", async ({ app, page }) => {
  app.files = {
    "plan.json": plan([]), "agents.json": { hosts: [] },
    "batches.json": { schema: 1, generated_at: at, batches: [batch("broken", "broken")] },
  }
  await app.open("#/now")
  const row = page.getByRole("article", { name: "broken" })
  await expect(row.getByText("Broken", { exact: true })).toBeVisible()
  await expect(row.getByText("Checks failed", { exact: true })).toBeVisible()
  await noSidewaysOverflow(page)
})

test("Now leaves out the batch section when a reader is refused the owner file", async ({ app, page }) => {
  const service = new Stub()
  service.become("guest")
  service.canWrite = false
  service.reader = ["sample"]
  await service.attach(page)
  await page.route("**/batches.json", (route) => route.fulfill({ status: 403 }))
  const refused = page.waitForResponse((response) => response.url().endsWith("/batches.json") && response.status() === 403)
  await app.open("#/now")
  await refused
  await expect(page.getByTestId("user-name")).toHaveText("guest")
  await expect(page.getByRole("heading", { name: "Now" })).toBeAttached()
  await expect(page.getByRole("region", { name: "Batches" })).toHaveCount(0)
})

test("Now shows the number of batches omitted by the release size limit", async ({ app, page }) => {
  app.files = {
    "plan.json": plan([]),
    "batches.json": { schema: 1, generated_at: at, batches: [batch("kept")], omitted: 12 },
  }
  await app.open("#/now")
  await expect(page.getByRole("article", { name: "kept" })).toBeVisible()
  await expect(page.getByText("12 batches left out because of the publication size limit.")).toBeVisible()
})
