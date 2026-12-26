import type { Page } from "@playwright/test"
import { asked, item, plan } from "./support/fixtures.ts"
import { moving, painted, still } from "./support/painted.ts"
import { expect, noSidewaysOverflow, test, touchTargets, type App } from "./support/test.ts"

const PROJECT = "#/project/harbour"
const phone = (page: Page) => (page.viewportSize()?.width ?? 0) < 640
const LONG = "Timber, sails and the other supplies"

/** Six groups, one with a long name, in a row of dependencies, and items not sorted yet. */
function files() {
  const names = [LONG, "Moorings", "Lanterns", "Weather and tides", "Rope walk", "Ferry times"]
  const items = names.flatMap((_, g) =>
    Array.from({ length: 7 }, (_, p) =>
      item("harbour", `G${g}P${p}-1`, "open", `G${g}P${p}`, g ? [`G${g - 1}P${p}-1`] : [], p === 0 ? asked : {}),
    ),
  )
  items.push(
    item("harbour", "G0P0", "open", "G0P0", [], { title: "Keep every record of the harbour in one place for good" }),
    item("harbour", "RULE-1", "open", "G0P1", [], { ...asked, kind: "decision" }),
    item("harbour", "UNSURE-1", "open", "G0P2"),
    // Waits for an item two columns away.
    item("harbour", "FAR-1", "open", "G3P0", ["G0P0-1"]),
    item("secret", "S-1", "open", "X"),
    item("field-notes", "NOTE-1", "open", "NOTES"),
    item("paper-trail", "P-1", "open", "PAPER"),
  )
  const groups = {
    schema: 1,
    groups: names.map((name, i) => ({ id: `g${i}`, name, long_name: `All about ${name.toLowerCase()}`, order: i + 1 })),
    phases: names
      .flatMap((_, g) => Array.from({ length: 7 }, (_, p) => ({ project: "harbour", phase: `G${g}P${p}`, group: `g${g}` })))
      .concat([{ project: "harbour", phase: "WAS-CALLED", group: "g1", same_as: "G1P0" } as never]),
    items: [{ key: "harbour:UNSURE-1", phase: "G0P2", confidence: "low", shown: "not-sorted-yet" }],
    projects: [
      { project: "harbour", name: "The harbour", order: 1, paused: false },
      { project: "secret", name: "Not for the list", hidden: true },
      { project: "field-notes", name: "Field notes", order: 2, paused: true },
      { project: "paper-trail", finished: true },
    ],
  }
  return { "plan.json": plan(items), "groups.json": groups }
}

test.beforeEach(({ app }) => {
  app.files = files()
})

async function graph(app: App, page: Page, hash = PROJECT) {
  await app.open(hash)
  if (phone(page)) {
    // The choice of the graph lasts while the page does.
    const choice = page.getByRole("button", { name: /^Show (graph|list)$/ })
    await expect(choice).toBeVisible()
    if ((await choice.textContent())!.includes("graph")) await choice.click()
  }
  await painted(page)
}

const linkCount = (page: Page) => page.getByTestId("link").count()
const group = (page: Page, id: string) => page.locator(`[data-testid="group-node"][data-group="${id}"]`)

/** Links whose line runs over a box that is neither its start nor its end, or over the head of an area. */
const overBoxes = (page: Page) =>
  page.evaluate(() => {
    const nodes = [...document.querySelectorAll<HTMLElement>('[data-testid="graph"] .react-flow__node')].map((n) => ({
      id: n.dataset.id!,
      area: n.classList.contains("react-flow__node-area"),
      r: n.getBoundingClientRect(),
      // Where the title bar of an open area ends.
      head: n.querySelector("button[aria-expanded]")?.getBoundingClientRect().bottom ?? 0,
    }))
    const holds = (outer: DOMRect, r: DOMRect) => r.left >= outer.left - 1 && r.right <= outer.right + 1 && r.top >= outer.top - 1 && r.bottom <= outer.bottom + 1
    const found = new Set<string>()
    for (const link of document.querySelectorAll('[data-testid="link"]')) {
      const [source, target] = [link.getAttribute("data-source")!, link.getAttribute("data-target")!]
      const ends = nodes.filter((n) => n.id === source || n.id === target)
      const line = link.querySelector<SVGPathElement>("path.react-flow__edge-path")!
      const matrix = line.getScreenCTM()!
      const length = line.getTotalLength()
      for (let at = 0; at <= length; at += 4) {
        const p = line.getPointAtLength(at).matrixTransform(matrix)
        for (const n of nodes) {
          if (ends.includes(n) || ends.some((e) => holds(e.r, n.r))) continue
          // Of an area the arrow comes from, only its head with the name must stay free.
          const bottom = n.area && ends.some((e) => holds(n.r, e.r)) ? n.head : n.r.bottom
          if (p.x > n.r.left + 2 && p.x < n.r.right - 2 && p.y > n.r.top + 2 && p.y < bottom - 2) found.add(`${source}>${target} over ${n.id}`)
        }
      }
    }
    return [...found]
  })

test("point 1: project names, hidden and finished projects, long names and merged phases", async ({ app, page }) => {
  await app.open()
  await expect(page.getByTestId("project-row")).toHaveCount(2)
  await expect(page.locator('[data-project="harbour"] a')).toHaveText("The harbour")
  await expect(page.locator('[data-project="field-notes"]').getByTestId("paused")).toHaveText("paused")
  await expect(page.getByRole("button", { name: "Finished projects (1)" })).toBeVisible()
  await expect(page.locator("main")).not.toContainText("Not for the list")
  await page.getByRole("combobox").fill("s 1 task")
  await expect(page.getByRole("option")).not.toContainText(["S-1"])
  await page.getByRole("combobox").fill("g1p0")
  await expect(page.getByRole("option")).toContainText(["The harbour"])
  await page.keyboard.press("Escape")

  await app.open(`${PROJECT}?open=g1&phase=WAS-CALLED`)
  await expect(page.getByTestId("panel").getByRole("heading", { name: "G1P0" })).toBeVisible()
  await expect(page.getByTestId("path")).toContainText("Projects›The harbour›Moorings›G1P0")
})

test("point 2: a group name is never cut off and the boxes are of one height", async ({ app, page }) => {
  await graph(app, page)
  const card = group(page, "g0")
  await expect(card).toHaveAttribute("title", `All about ${LONG.toLowerCase()}`)
  await expect(card).toHaveAccessibleDescription(`All about ${LONG.toLowerCase()}`)
  const measure = () =>
    page.getByTestId("group-node").evaluateAll((cards) => ({
      heights: [...new Set(cards.map((c) => Math.round(c.getBoundingClientRect().height)))],
      cut: cards
        .flatMap((c) => [...c.querySelectorAll<HTMLElement>('[data-testid="group-name"]')])
        .filter((n) => n.scrollWidth > n.clientWidth + 1 || n.scrollHeight > n.clientHeight + 1 || getComputedStyle(n).textOverflow === "ellipsis").length,
    }))
  expect(await measure()).toMatchObject({ cut: 0, heights: [expect.any(Number)] })
  await group(page, "g1").click()
  await painted(page)
  expect(await measure()).toMatchObject({ cut: 0, heights: [expect.any(Number)] })
  await group(page, "g0").click()
  await painted(page)
  const name = page.locator('[data-testid="group-area"][data-group="g0"]').getByTestId("group-name")
  await expect(name).toHaveText(LONG)
  expect(await name.evaluate((n) => n.scrollWidth <= n.clientWidth + 1)).toBe(true)
})

// What is not sorted yet is one line, not a group, that opens one list; the name is older.
test("point 3: the unsorted stand in the last group, Not sorted yet, drawn quieter", async ({ app, page }) => {
  await graph(app, page)
  await expect(page.locator('[data-group="other"]')).toHaveCount(0)
  const line = page.getByTestId("unsorted")
  await expect(line).toHaveText("Not sorted yet: 1")
  await line.click()
  await expect(page.getByTestId("panel").getByTestId("item-row")).toContainText(["UNSURE-1"])
  await app.open(`${PROJECT}?open=other`)
  await expect(page.getByTestId("panel").getByTestId("item-row")).toContainText(["UNSURE-1"])
})

test("point 4: no arrow at first; the switch shows all of them and is kept", async ({ app, page }) => {
  await graph(app, page)
  expect(await linkCount(page)).toBe(0)
  await expect(page.getByText("arrows point at")).toBeHidden()
  if (!phone(page)) {
    await group(page, "g1").hover()
    await expect.poll(() => linkCount(page)).toBeGreaterThan(0)
    await expect(page.getByText("arrows point at")).toBeVisible()
    await page.mouse.move(2, 2)
    await expect.poll(() => linkCount(page)).toBe(0)
  }
  const all = page.getByRole("switch", { name: "Show all links" })
  await expect(all).toHaveAttribute("aria-checked", "false")
  await all.click()
  await expect.poll(() => linkCount(page)).toBeGreaterThan(5)
  await page.reload()
  await expect(page.getByTestId("legend")).toBeVisible()
  await expect(all).toHaveCount(phone(page) ? 0 : 1)
  if (phone(page)) await page.getByRole("button", { name: "Show graph" }).click()
  await expect(all).toHaveAttribute("aria-checked", "true")
  await expect.poll(() => linkCount(page)).toBeGreaterThan(5)
})

test("point 4: no arrow runs over a box that is neither its start nor its end", async ({ app, page }) => {
  await app.open(PROJECT)
  await page.evaluate(() => localStorage.setItem("plangraph-ui.all-links", "true"))
  for (const hash of [PROJECT, `${PROJECT}?open=g1`, `${PROJECT}?open=g0,g3`]) {
    await graph(app, page, hash)
    await page.waitForTimeout(350)
    expect(await linkCount(page)).toBeGreaterThan(3)
    expect(await overBoxes(page)).toEqual([])
  }
  if (phone(page)) return
  await page.locator('[data-phase="G3P0"]').hover()
  await expect.poll(() => page.locator('[data-testid="link"][data-tone="active"]').count()).toBeGreaterThan(0)
  await page.waitForTimeout(350)
  expect(await overBoxes(page)).toEqual([])
})

test("point 5: decisions wait for nobody, and the signs are explained in words", async ({ app, page }) => {
  await app.open(PROJECT)
  const legend = page.getByTestId("legend")
  await expect(legend).toBeVisible()
  for (const word of ["waits for the owner", "done", "in work", "waiting", "missing"]) await expect(legend).toContainText(word)
  if (phone(page)) {
    const row = page.locator('[data-testid="group-row"][data-group="g0"]')
    await expect(row.getByTestId("needs")).toContainText("1")
  } else {
    await painted(page)
    await expect(group(page, "g0").getByTestId("needs")).toHaveText("1 waits for the owner")
  }
  await app.open("#sel=harbour:RULE-1")
  await expect(page.getByTestId("details")).toBeVisible()
  await expect(page.getByTestId("details")).not.toContainText("waits for the owner")
  await app.open("#sel=harbour:G0P0-1")
  await expect(page.getByTestId("details")).toContainText("waits for the owner")
  if (!phone(page)) await painted(page)
  await noSidewaysOverflow(page)
})

test("point 6: a phase box shows the title of its own item under the id", async ({ app, page }) => {
  await app.open(`${PROJECT}?open=g0`)
  const phase = (name: string) => page.locator(`[data-testid="${phone(page) ? "phase-row" : "phase-node"}"][data-phase="${name}"]`)
  await expect(phase("G0P0").getByTestId("phase-title")).toHaveText("Keep every record of the harbour in one place for good")
  if (phone(page)) await touchTargets(page)
  await expect(phase("G0P0")).toContainText("G0P0")
  await expect(phase("G0P1").getByTestId("phase-title")).toHaveCount(0)
  if (phone(page)) return
  await painted(page)
  const heights = await page.getByTestId("phase-node").evaluateAll((all) => [...new Set(all.map((p) => Math.round(p.getBoundingClientRect().height)))])
  expect(heights).toHaveLength(1)
})

test("point 7: after each click the opened group is readable and others show", async ({ app, page }) => {
  await graph(app, page)
  const check = async (id: string) => {
    await still(page, () => painted(page))
    const seen = await page.evaluate((id) => {
      const view = document.querySelector('[data-testid="graph"]')!.getBoundingClientRect()
      const zoom = new DOMMatrix(getComputedStyle(document.querySelector(".react-flow__viewport")!).transform).a
      const area = document.querySelector(`.react-flow__node[data-id="g:${id}"]`)!.getBoundingClientRect()
      const boxes = [...document.querySelectorAll<HTMLElement>('.react-flow__node[data-id^="g:"]')]
      const neighbours = boxes.filter((b) => {
        const r = b.getBoundingClientRect()
        const x = Math.min(r.right, view.right) - Math.max(r.left, view.left)
        const y = Math.min(r.bottom, view.bottom) - Math.max(r.top, view.top)
        return b.dataset.id !== `g:${id}` && x > 16 && y > 16
      })
      // The smallest text of the boxes, as the screen shows it.
      const sizes = [...document.querySelectorAll<HTMLElement>(".react-flow__node span, .react-flow__node b")]
        .filter((s) => s.childElementCount === 0 && s.textContent!.trim() && !s.closest(".sr-only"))
        .map((s) => Number.parseFloat(getComputedStyle(s).fontSize) * zoom)
      return { smallest: Math.min(...sizes), neighbours: neighbours.length, head: area.top >= view.top - 1 && area.top < view.bottom - 40 && area.left >= view.left - 1 && area.left < view.right - 80 }
    }, id)
    expect(seen.smallest).toBeGreaterThanOrEqual(11.9)
    expect(seen.neighbours).toBeGreaterThan(0)
    expect(seen.head).toBe(true)
  }
  for (const id of ["g0", "g1", "g3"]) {
    // A box that is outside the view is reached with the keyboard.
    await page.locator(`[data-box="g:${id}"]`).focus()
    await page.keyboard.press("Enter")
    await expect(page.locator(`[data-testid="group-area"][data-group="${id}"]`)).toBeVisible()
    await check(id)
  }
  const fitted = await moving(page)
  await page.getByRole("button", { name: "Fit the graph" }).click()
  await still(page, fitted)
  const outside = await page.evaluate(() => {
    const view = document.querySelector('[data-testid="graph"]')!.getBoundingClientRect()
    return [...document.querySelectorAll(".react-flow__node")].filter((n) => {
      const r = n.getBoundingClientRect()
      return r.left < view.left - 1 || r.right > view.right + 1 || r.top < view.top - 1 || r.bottom > view.bottom + 1
    }).length
  })
  expect(outside).toBe(0)
})

test("point 7: opening a phase keeps the group's name and the phase in view", async ({ app, page }) => {
  test.skip(phone(page), "on the phone the phase is a page of its own")
  await graph(app, page)
  await group(page, "g0").click()
  await still(page, () => painted(page))
  // The phase furthest to the right of the opened group.
  const phases = page.getByTestId("phase-node")
  const lefts = await phases.evaluateAll((all) => all.map((p) => p.getBoundingClientRect().left))
  const revealed = await moving(page)
  await phases.nth(lefts.indexOf(Math.max(...lefts))).click()
  await expect(page.getByTestId("panel")).toBeVisible()
  await painted(page)
  await still(page, revealed)
  const hidden = await page.evaluate(() => {
    const view = document.querySelector('[data-testid="graph"]')!.getBoundingClientRect()
    return [
      document.querySelector('[data-testid="group-area"] [data-testid="group-name"]')!,
      document.querySelector('[data-testid="phase-node"][aria-pressed="true"]')!,
    ].filter((el) => {
      const r = el.getBoundingClientRect()
      return r.left < view.left - 1 || r.right > view.right + 1 || r.top < view.top - 1 || r.bottom > view.bottom + 1
    }).length
  })
  expect(hidden).toBe(0)
})

test("point 2: nothing but the list itself scrolls, so the toolbar stays", async ({ app, page }) => {
  await app.open(`${PROJECT}?open=g0,g1,g2`)
  await expect(page.getByTestId("legend")).toBeVisible()
  if (!phone(page)) await painted(page)
  const over = await page.evaluate(() => {
    const main = document.querySelector("main")!
    return [main, ...main.querySelectorAll(":scope > div > div")].map((el) => el.scrollHeight - el.clientHeight)
  })
  expect(over.every((n) => n <= 1)).toBe(true)
})
