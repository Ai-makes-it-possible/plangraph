import { expect, test } from "vitest"
import { duration, secondsSince } from "./format"

test("time spans use the largest sensible unit", () => {
  expect([duration(5), duration(125), duration(3 * 3600 + 120), duration(5 * 86400)]).toEqual([
    "5 s",
    "2 min",
    "3 h 2 min",
    "5 days",
  ])
})

test("a stamp that cannot be read has no age", () => {
  expect(secondsSince(null, 0)).toBeNull()
  expect(secondsSince("soon", 0)).toBeNull()
  expect(secondsSince("1970-01-01T00:00:00Z", 2000)).toBe(2)
})
