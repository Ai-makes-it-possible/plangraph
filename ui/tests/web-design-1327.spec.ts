import { webDesignFixture } from "./support/design-fixture.ts"
import { chooseSettingsArea, expect, noSidewaysOverflow, test } from "./support/test.ts"

test("the compact pages fit the large fixture in light and dark", async ({ app, page }) => {
  test.setTimeout(90_000)
  app.files = webDesignFixture()
  const size = page.viewportSize()!
  const width = size.width === 1440 ? 1400 : size.width
  await page.setViewportSize({ width, height: size.height })
  for (const colorScheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme, reducedMotion: "reduce" })
    await app.open("#/")
    await expect(page.getByTestId("project-row").first()).toBeVisible()
    await noSidewaysOverflow(page)
    await page.locator('[data-project="harbour"]').getByRole("link", { name: "1 wish", exact: true }).click()
    await expect(page.getByRole("complementary", { name: "Project wishes" })).toBeVisible()
    await noSidewaysOverflow(page)

    await app.open("#/now")
    await expect(page.getByTestId("host-card")).toHaveCount(4)
    await expect(page.getByTestId("run")).toHaveCount(40)
    await expect(page.getByRole("img", { name: "Processor load", exact: true })).toHaveCount(4)
    await noSidewaysOverflow(page)

    await app.open("#/telemetry")
    const grouping = page.getByRole("combobox", { name: "Group by" })
    for (const group of ["kind", "computer", "project"]) {
      await grouping.selectOption(group)
      await expect(page.getByRole("region", { name: /Processor load/ }).first()).toBeVisible()
      await noSidewaysOverflow(page)
    }
    await grouping.selectOption("kind")
    await page.getByRole("button", { name: "Export Items done" }).click()
    await expect(page.getByRole("dialog")).toBeVisible()
    await noSidewaysOverflow(page)
    await page.keyboard.press("Escape")

    await app.open("#/settings")
    await expect(page.getByTestId("setting")).toHaveCount(5)
    await page.getByTestId("setting").first().locator("summary").click()
    await noSidewaysOverflow(page)
    await chooseSettingsArea(page, "Computers")
    await expect(page.getByRole("heading", { name: "Computers", exact: true })).toBeVisible()
    await noSidewaysOverflow(page)
  }
})
