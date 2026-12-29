import { createElement } from "react"
import { renderToStaticMarkup } from "react-dom/server"
import { expect, test } from "vitest"
import { BatchList } from "./NowBatches"
import { loadFile } from "@/data/load"
import { BATCH_STEPS, readBatches } from "@/model/nowBatches"

const at = 1_800_000_000
const pull = "https://github.com/example/sample/pull/42"

/** Render the same data the fixture browser receives. */
function batch(state: "done" | "waiting" | "broken", reason: string | null, link = pull, focus = "review") {
  const data = readBatches({ schema: 1, generated_at: at, batches: [{
    id: "pick-fixture", computer: "fixture-node", items: ["sample:BUILD"], updated_at: at,
    steps: BATCH_STEPS.map((step) => {
      const status = step === focus ? state : step === "land" && state !== "done" ? "missing" : "done"
      return { step, state: status, at: status === "missing" ? null : at,
        reason: step === focus ? reason : null, link: step === "land" ? link : null }
    }),
  }] })
  return renderToStaticMarkup(createElement(BatchList, { batches: { ok: true, data } }))
}

test("a finished batch renders eight times and its pull request proof", () => {
  const view = batch("done", null)
  expect(view.match(/<time /g)).toHaveLength(8)
  expect(view).toContain("fixture-node")
  expect(view).toContain(`href="${pull}"`)
})

test("a waiting batch renders a stored reason and a distinct missing step", () => {
  const view = batch("waiting", "unknown_reason_code")
  expect(view).toContain(">Waiting<")
  expect(view).toContain(">Missing<")
  expect(view).toContain(">unknown_reason_code<")
  expect(batch("waiting", "timeout")).toContain(">No result came in time.<")
  expect(batch("waiting", "constructor")).toContain(">constructor<")
})

test("a broken batch renders the program reason", () => {
  for (const stage of ["review", "install", "close"]) {
    const view = batch("broken", "Recorded failure reason", pull, stage)
    expect(view).toContain(">Broken<")
    expect(view).toContain(">First broken stage<")
    expect(view).toContain(">Recorded failure reason<")
  }
})

test("an untrusted proof link is not rendered", () => {
  const view = batch("done", null, "https://untrusted.example/fake")
  expect(view).not.toContain("https://untrusted.example/fake")
})

test("a refused batch file has no section while a server error remains visible", async () => {
  for (const status of [401, 403, 404, 500]) {
    const batches = await loadFile("./batches.json", readBatches, async () => new Response(null, { status }))
    const view = renderToStaticMarkup(createElement(BatchList, { batches }))
    if (status === 500) expect(view).toContain("The batch records could not be read.")
    else expect(view).toBe("")
  }
})

test("the batch section reports how many rows the publisher left out", () => {
  const data = readBatches({ schema: 1, generated_at: at, batches: [], omitted: 1 })
  const view = renderToStaticMarkup(createElement(BatchList, { batches: { ok: true, data } }))
  expect(view).toContain("1 batch left out because of the publication size limit.")
  expect(view).not.toContain("No recorded batches")
})
