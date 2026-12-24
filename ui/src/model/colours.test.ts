import { readFileSync } from "node:fs"
import { describe, expect, test } from "vitest"
import { readPlan } from "@/data/plan"
import { COLOURS, projectColours } from "./colours"

const row = (project: string, id: string, created: string | null) => ({ project, id, key: `${project}:${id}`, title: id, state: "open", depends_on: [], ...(created && { created_at: created }) })
const colours = (...rows: ReturnType<typeof row>[]) => Object.fromEntries(projectColours(readPlan({ items: rows }).items))

const FIRST = [row("tools", "B", "2030-01-03T00:00:00Z"), row("harbour", "A", "2030-01-02T00:00:00Z"), row("harbour", "C", "2030-01-09T00:00:00Z"), row("orchard", "D", "2030-01-04T00:00:00Z")]

describe("T1: the colour of a project", () => {
  test("goes by the oldest item of each project", () => {
    expect(colours(...FIRST)).toEqual({ harbour: 0, tools: 1, orchard: 2 })
  })
  test("is the name's order where the times are equal, and first without a time", () => {
    const same = "2030-01-01T00:00:00Z"
    expect(colours(row("zoo", "A", null), row("yak", "A", null), row("bee", "A", same), row("ant", "A", same))).toEqual({ yak: 0, zoo: 1, ant: 2, bee: 3 })
  })
  test("moves none when a dated project is added beside one without a time", () => {
    const before = [row("zoo", "A", null), row("ant", "A", "2030-01-01T00:00:00Z")]
    expect(colours(...before)).toEqual({ zoo: 0, ant: 1 })
    expect(colours(...before, row("new", "A", "2030-02-01T00:00:00Z"))).toEqual({ zoo: 0, ant: 1, new: 2 })
  })
  test("stays when a later project is added", () => {
    expect(colours(row("new", "A", "2030-02-01T00:00:00Z"), ...FIRST)).toEqual({ harbour: 0, tools: 1, orchard: 2, new: 3 })
  })
  test("starts again after the last one", () => {
    const many = Array.from({ length: COLOURS + 2 }, (_, n) => row(`p${String(n).padStart(2, "0")}`, "A", "2030-01-01T00:00:00Z"))
    expect(Object.values(colours(...many))).toEqual([...Array.from({ length: COLOURS }, (_, n) => n), 0, 1])
  })
})

type Rgb = [number, number, number]
const linear = (c: number) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4)
const fromHex = (hex: string) => [1, 3, 5].map((at) => linear(parseInt(hex.slice(at, at + 2), 16) / 255)) as Rgb

/** OKLab to linear sRGB and back. */
function fromLab([L, a, b]: Rgb): Rgb {
  const [l, m, s] = [L + 0.3963377774 * a + 0.2158037573 * b, L - 0.1055613458 * a - 0.0638541728 * b, L - 0.0894841775 * a - 1.291485548 * b].map((v) => v ** 3) as Rgb
  return [4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s, -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s, -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s].map((v) => Math.min(Math.max(v, 0), 1)) as Rgb
}
function toLab([r, g, b]: Rgb): Rgb {
  const [l, m, s] = [0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b, 0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b, 0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b].map(Math.cbrt) as Rgb
  return [0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s, 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s, 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s]
}
const luminance = ([r, g, b]: Rgb) => 0.2126 * r + 0.7152 * g + 0.0722 * b
const contrast = (one: Rgb, other: Rgb) => {
  const [low, high] = [luminance(one), luminance(other)].sort((a, b) => a - b) as [number, number]
  return (high + 0.05) / (low + 0.05)
}

// The test runner gives a style sheet as an empty module, so the file is read.
const css = readFileSync(new URL("../index.css", import.meta.url), "utf8")
const dark = css.slice(css.indexOf("@media (prefers-color-scheme: dark) {\n  [data-project-colour"))
const light = css.slice(0, css.indexOf("@media (prefers-color-scheme: dark) {\n  [data-project-colour"))
/** The backgrounds of one theme, from the first block that names them. */
const backgrounds = (theme: "light" | "dark") =>
  ["background", "card", "muted"].map((name) => {
    const all = [...css.matchAll(new RegExp(`--${name}: oklch\\(([\\d.]+) ([\\d.]+) ([\\d.]+)\\)`, "g"))]
    const [L, C, h] = all[theme === "light" ? 0 : 1]!.slice(1).map(Number) as Rgb
    return fromLab([L, C * Math.cos((h * Math.PI) / 180), C * Math.sin((h * Math.PI) / 180)])
  })

describe.each([["light", light], ["dark", dark]] as const)("T2: the colours of the %s theme", (theme, part) => {
  const values = [...part.matchAll(/\[data-project-colour="(\d+)"\] \{ --project: (#[0-9a-f]{6}); \}/g)]
  const found = values.map((match) => fromHex(match[2]!))

  test("are one for each number", () => {
    expect(values.map((match) => Number(match[1]))).toEqual(Array.from({ length: COLOURS }, (_, n) => n))
    expect(COLOURS).toBeGreaterThanOrEqual(12)
  })
  test("stand against every background as a mark and under the colour of the page as text", () => {
    for (const colour of found) {
      for (const background of backgrounds(theme)) expect(contrast(colour, background)).toBeGreaterThanOrEqual(3)
      expect(contrast(colour, backgrounds(theme)[0]!)).toBeGreaterThanOrEqual(4.5)
    }
  })
  test("are clearly different", () => {
    const labs = found.map(toLab)
    const distances = labs.flatMap((one, i) => labs.slice(i + 1).map((other) => Math.hypot(one[0] - other[0], one[1] - other[1], one[2] - other[2])))
    expect(Math.min(...distances)).toBeGreaterThanOrEqual(0.09)
  })
})
