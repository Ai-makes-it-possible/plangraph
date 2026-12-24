import { expect, test, type APIRequestContext, type Page } from "@playwright/test"

/** The test proxy of `kept::a_save_is_kept`; without it there is nothing to run against. */
const base = process.env.OWNER_WEB_KEPT_BASE

const status = (page: Page) => page.getByTestId("answer-status")
const mine = (page: Page) => page.getByTestId("your-answer")
const choose = (page: Page, name: string) => page.getByRole("radio", { name: new RegExp(`^${name}`) }).click()
const save = (page: Page) => page.getByRole("button", { name: "Save answer", exact: true }).click()
const savedAs = (login: string) => new RegExp(`^Saved under your login, ${login}, \\d{4}-\\d\\d-\\d\\d \\d\\d:\\d\\d UTC$`)

interface Row {
  key: string
  options: string[]
  login: string
}

test("a saved answer is kept", async ({ page, request }) => {
  expect(base, "run it by cargo test, see docs/owner-web.md").toBeTruthy()
  const order = async (context: APIRequestContext, name: string) => {
    const response = await context.get(`${base}/__test__/${name}`, { timeout: 90_000 })
    expect(response.ok()).toBe(true)
    return response.json()
  }
  const run = (name: string) => order(request, name)
  const answers = async (name = "answers"): Promise<Row[]> => (await run(name)).answers
  const rows = async () => (await run("rows")).rows.length as number
  const thrown: string[] = []
  page.on("pageerror", (error) => thrown.push(error.message))
  // Every answer the page sends, with what came back.
  const sent: { body: string; status: number }[] = []
  page.on("response", (response) => {
    const asked = response.request()
    if (asked.method() === "POST" && asked.url().endsWith("/next/api/answer")) {
      sent.push({ body: asked.postData() ?? "", status: response.status() })
    }
  })

  await page.goto(`${base}/#/questions/demo:ASK`)
  await choose(page, "Yes")
  await save(page)
  await expect(status(page)).toHaveText(savedAs("owner"))
  await page.reload()
  await expect(mine(page)).toHaveText("Your answer: Yes")

  await run("restart")
  await page.reload()
  await expect(mine(page)).toHaveText("Your answer: Yes")
  await expect(status(page)).toHaveText(savedAs("owner"))
  expect((await answers()).map((a) => [a.key, a.login, a.options])).toEqual([["demo:ASK", "owner", ["yes"]]])

  await choose(page, "No")
  await save(page)
  await expect(mine(page)).toHaveText("Your answer: No")
  expect((await answers()).map((a) => a.options)).toEqual([["no"]])
  expect(await rows()).toBe(2)

  // With the keeper down the outcome is not known; the kept request is repeated and stored once.
  await run("keeper-down")
  sent.length = 0
  await choose(page, "Yes")
  await save(page)
  await expect(status(page)).toHaveText("Not confirmed yet", { timeout: 60_000 })
  // The send and its three repeats have all returned before the keeper is back.
  await expect.poll(() => sent.length, { timeout: 60_000 }).toBe(4)
  expect(sent.every((s) => s.status === 504)).toBe(true)
  const kept = sent[0]?.body
  expect(sent.map((s) => s.body)).toEqual([kept, kept, kept, kept])
  await run("keeper-up")
  expect(await rows()).toBe(2)
  sent.length = 0
  await page.reload()
  await expect(status(page)).toHaveText(savedAs("owner"), { timeout: 60_000 })
  await expect(mine(page)).toHaveText("Your answer: Yes")
  expect(sent).toEqual([{ body: kept, status: 200 }])
  expect(await rows()).toBe(3)

  // The keeper stores the answer and its reply is lost: the repeat finds it.
  await run("lose-reply")
  sent.length = 0
  await choose(page, "No")
  await save(page)
  await expect.poll(() => sent.length, { timeout: 60_000 }).toBe(2)
  await expect(mine(page)).toHaveText("Your answer: No")
  await expect(status(page)).toHaveText(savedAs("owner"))
  // The keeper said it had stored the message, the reply was dropped, and the same request came again.
  expect((await run("lost")).replies).toBe(1)
  expect(sent.map((s) => s.status)).toEqual([504, 200])
  expect(sent[1]?.body).toBe(sent[0]?.body)
  expect(await rows()).toBe(4)
  expect((await answers()).map((a) => a.options)).toEqual([["no"]])

  // The test login proves the same way and leaves the owner's answers as they are.
  await run("as-probe")
  await page.goto(`${base}/#/questions/demo:TRY`)
  await page.reload()
  await choose(page, "Yes")
  await save(page)
  await expect(status(page)).toHaveText(savedAs("probe"))
  await page.reload()
  await expect(mine(page)).toHaveText("Your answer: Yes")
  expect((await answers("tests")).map((a) => [a.key, a.login])).toEqual([["demo:TRY", "probe"]])
  expect((await answers()).map((a) => a.key)).toEqual(["demo:ASK"])
  await page.goto(`${base}/#/questions/demo:ASK`)
  await expect(page.getByTestId("question-view")).toBeVisible()
  await expect(mine(page)).toHaveCount(0)
  await choose(page, "Yes")
  await save(page)
  await expect(status(page)).toHaveText("Not saved: this login saves for its test item only")
  expect(await rows()).toBe(4)
  expect(thrown).toEqual([])
})
