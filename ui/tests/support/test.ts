import { createServer, type Server } from "node:http"
import { readFile } from "node:fs/promises"
import { extname, join, normalize } from "node:path"
import { fileURLToPath } from "node:url"
import { expect, test as base, type Page } from "@playwright/test"
import { plan } from "./fixtures.ts"

const dist = fileURLToPath(new URL("../../dist", import.meta.url))
const TYPES: Record<string, string> = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css" }
/** The page is served below a folder, to prove that all of its addresses are relative. */
const PREFIX = "/some/next/"

function serve(): Promise<Server> {
  const server = createServer(async (request, response) => {
    const path = normalize(new URL(request.url ?? "/", "http://local").pathname)
    const file = path.startsWith(PREFIX) ? path.slice(PREFIX.length) || "index.html" : null
    try {
      if (file === null) throw new Error("outside")
      const body = await readFile(join(dist, file))
      response.writeHead(200, { "content-type": TYPES[extname(file)] ?? "application/octet-stream" }).end(body)
    } catch {
      response.writeHead(404).end()
    }
  })
  return new Promise((done) => server.listen(0, "127.0.0.1", () => done(server)))
}

export interface App {
  /** Contents of the files beside the page; a name left out is a missing file. */
  files: Record<string, unknown>
  open(hash?: string): Promise<void>
  /** The address of the page. */
  base: string
  /** Problems seen so far: console errors, thrown errors, requests to another server. */
  problems: string[]
}

async function app(page: Page, origin: string): Promise<App> {
  const self: App = {
    files: { "plan.json": plan() },
    problems: [],
    base: `${origin}${PREFIX}`,
    async open(hash = "") {
      await page.goto(`${origin}${PREFIX}${hash}`)
    },
  }
  await page.route("**/*.json", async (route) => {
    const name = new URL(route.request().url()).pathname.slice(PREFIX.length)
    const content = self.files[name]
    if (content === undefined) return route.fulfill({ status: 404, body: "" })
    const body = typeof content === "string" ? content : JSON.stringify(content)
    return route.fulfill({ status: 200, contentType: "application/json", body })
  })
  page.on("console", (message) => {
    // A missing side file and a service that does not save are normal states; the browser still logs the request.
    const at = message.location().url
    const missing = message.text().startsWith("Failed to load resource") && (at.endsWith(".json") || at.includes("/next/api/"))
    if (message.type() === "error" && !missing) self.problems.push(`console: ${message.text()}`)
  })
  page.on("pageerror", (error) => self.problems.push(`thrown: ${error.message}`))
  page.on("request", (request) => {
    const url = request.url()
    if (!url.startsWith(origin) && !url.startsWith("data:") && !url.startsWith(`blob:${origin}/`)) self.problems.push(`outside request: ${url}`)
  })
  return self
}

export const test = base.extend<{ app: App }, { origin: string }>({
  origin: [
    async ({}, use) => {
      const server = await serve()
      const address = server.address()
      if (!address || typeof address === "string") throw new Error("no port")
      await use(`http://127.0.0.1:${address.port}`)
      server.close()
    },
    { scope: "worker" },
  ],
  app: async ({ page, origin }, use) => {
    const it = await app(page, origin)
    await use(it)
    expect(it.problems).toEqual([])
  },
})

export const noSidewaysOverflow = async (page: Page) => {
  const sizes = await page.evaluate(() => {
    const main = document.querySelector("main")
    return {
      page: document.documentElement.scrollWidth - document.documentElement.clientWidth,
      main: main ? main.scrollWidth - main.clientWidth : 0,
    }
  })
  expect(sizes).toEqual({ page: 0, main: 0 })
}

/** Every visible control is at least 40 px high and wide. */
export const touchTargets = async (page: Page) => {
  const small = await page.evaluate(() =>
    [...document.querySelectorAll<HTMLElement>("a[href], button, input, [role=switch]")]
      // Links inside running text are not buttons.
      .filter((el) => !el.closest("[data-inline]") && el.checkVisibility())
      .map((el) => ({ el, box: el.getBoundingClientRect() }))
      .filter(({ box }) => box.width > 0 && (box.height < 39.5 || box.width < 39.5))
      .map(({ el, box }) => `${el.tagName} "${(el.ariaLabel ?? el.textContent ?? "").slice(0, 40)}" ${Math.round(box.width)}x${Math.round(box.height)}`),
  )
  expect(small).toEqual([])
}

export { expect }

/** Disclose the relevant agent group before checking its individual runs. */
export async function openAgentRows(page: Page) {
  const rows = page.locator("details[data-agent-group]")
  await rows.first().waitFor()
  for (const group of await rows.all()) {
    if (!(await group.evaluate((node) => (node as HTMLDetailsElement).open))) await group.locator(":scope > summary").click()
  }
}

/** Use the responsive control for the requested settings area. */
export async function chooseSettingsArea(page: Page, area: string) {
  const picker = page.getByRole("combobox", { name: "Area", exact: true })
  if (page.viewportSize()!.width < 768) await picker.selectOption(area)
  else await page.getByRole("navigation", { name: "Settings areas" }).getByRole("button", { name: new RegExp(`^${area}( |$)`) }).click()
}
