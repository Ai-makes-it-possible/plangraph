import { plan } from "./support/fixtures.ts"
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
