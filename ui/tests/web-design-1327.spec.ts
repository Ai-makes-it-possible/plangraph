import { mkdir } from "node:fs/promises"
import { fileURLToPath } from "node:url"
import { webDesignFixture } from "./support/design-fixture.ts"
import { chooseSettingsArea, expect, noSidewaysOverflow, test } from "./support/test.ts"

const directory = fileURLToPath(new URL("../../reviews/pictures-web-design-1327/", import.meta.url))

test("the compact pages fit the large fixture in light and dark", async ({ app, page }, info) => {
  test.setTimeout(90_000)
  app.files = webDesignFixture()
  const size = page.viewportSize()!
  const width = size.width === 1440 ? 1400 : size.width
  await page.setViewportSize({ width, height: size.height })
  const screenshots = process.env.WEB_DESIGN_PICTURES === "1" && info.project.name !== "laptop"
  if (screenshots) await mkdir(directory, { recursive: true })
  for (const colorScheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme, reducedMotion: "reduce" })
    const picture = async (name: string) => {
      await noSidewaysOverflow(page)
      if (screenshots) await page.screenshot({ path: `${directory}${name}-${width}-${colorScheme}.png`, animations: "disabled" })
    }

    await app.open("#/")
    await expect(page.getByTestId("project-row").first()).toBeVisible()
    await picture("projects")
    await page.locator('[data-project="harbour"]').getByRole("link", { name: "1 wish", exact: true }).click()
    await expect(page.getByRole("complementary", { name: "Project wishes" })).toBeVisible()
    await picture("project-wishes")

    await app.open("#/now")
    await expect(page.getByTestId("host-card")).toHaveCount(4)
    await expect(page.getByTestId("run")).toHaveCount(40)
    await expect(page.getByRole("img", { name: "Processor load", exact: true })).toHaveCount(4)
    await picture("now")

    await app.open("#/telemetry")
    const grouping = page.getByRole("combobox", { name: "Group by" })
    for (const group of ["kind", "computer", "project"]) {
      await grouping.selectOption(group)
      await expect(page.getByRole("region", { name: /Processor load/ }).first()).toBeVisible()
      await picture(`telemetry-${group}`)
    }
    await grouping.selectOption("kind")
    await page.getByRole("button", { name: "Export Items done" }).click()
    await expect(page.getByRole("dialog")).toBeVisible()
    await picture("telemetry-export")
    await page.keyboard.press("Escape")

    await app.open("#/settings")
    await expect(page.getByTestId("setting")).toHaveCount(5)
    await page.getByTestId("setting").first().locator("summary").click()
    await picture("settings-differs")
    await chooseSettingsArea(page, "Computers")
    await expect(page.getByRole("heading", { name: "Computers", exact: true })).toBeVisible()
    await picture("settings-computers")
  }
})
