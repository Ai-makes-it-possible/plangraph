import { expect, test } from "vitest"
import { readPulls } from "./pulls"

test("reads pull requests, keeps only web links and calls an unnamed reason unknown", () => {
  const file = readPulls({
    schema: 1,
    generated_at: "2030-01-01T00:00:00Z",
    last_good_at: "2030-01-01T00:00:00Z",
    error: null,
    pull_requests: [
      { number: 4, title: "Four", url: "javascript:alert(1)", items: ["alpha:A", 3], waits_for: "something", detail: 2, queue_position: 1 },
      { title: "no number" },
    ],
  })
  expect(file.pullRequests).toEqual([
    expect.objectContaining({ number: 4, url: null, items: ["alpha:A"], waitsFor: "unknown", detail: "2", queuePosition: 1 }),
  ])
  expect(() => readPulls({ schema: 9, pull_requests: [] })).toThrow()
})
