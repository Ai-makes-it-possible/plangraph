import { expect, test } from "vitest"
import { compactStorage, duration, secondsSince } from "./format"
import { formats } from "./locale"

test("compact storage picks each unit independently and preserves small positive readings", () => {
  expect(compactStorage(26.6, 2010)).toBe("26.6 GiB of 1.96 TiB")
  expect(compactStorage(861, 1007)).toBe("861 of 1,007 GiB")
  expect(compactStorage(1007, null)).toBe("1,007 GiB")
  expect(compactStorage(1024, null)).toBe("1 TiB")
  expect(compactStorage(192, 246)).toBe("192 of 246 GiB")
  expect(compactStorage(0.0000266, 2010)).toBe("0.0000266 GiB of 1.96 TiB")
})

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

test("numbers without a profile use the browser's locale at either precision", () => {
  const { number } = formats()
  expect(number(1007)).toBe(new Intl.NumberFormat().format(1007))
  expect(number(1007.5, 1)).toBe(new Intl.NumberFormat(undefined, {
    minimumFractionDigits: 1, maximumFractionDigits: 1,
  }).format(1007.5))
})
