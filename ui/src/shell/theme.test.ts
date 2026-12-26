import { expect, test } from "vitest"
import { forceColours, type Rule } from "./theme"

const media = (mediaText: string, cssRules: Rule[] = []) => ({ media: { mediaText }, cssRules: Object.assign(cssRules) })

test("light and dark switch every rule for the system's colours, system gives them back", () => {
  const inner = media("(prefers-color-scheme: dark)")
  const other = media("(width >= 40rem)")
  const layer = { cssRules: [media("(prefers-color-scheme: dark)", [inner])] }
  const sheet = [layer, other, {}]
  const read = () => [(layer.cssRules[0] as ReturnType<typeof media>).media.mediaText, inner.media.mediaText, other.media.mediaText]
  forceColours([sheet], "dark")
  expect(read()).toEqual(["all", "all", "(width >= 40rem)"])
  forceColours([sheet], "light")
  expect(read()).toEqual(["not all", "not all", "(width >= 40rem)"])
  forceColours([sheet], "system")
  expect(read()).toEqual(["(prefers-color-scheme: dark)", "(prefers-color-scheme: dark)", "(width >= 40rem)"])
})
