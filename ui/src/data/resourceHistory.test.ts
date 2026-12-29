import { describe, expect, it } from "vitest"
import { createElement } from "react"
import { renderToStaticMarkup } from "react-dom/server"
import { seriesColour } from "@/model/metricColours"
import { Trend, TrendSwatch, trendPaths } from "@/components/Trend"
import { observedRange, readResourceHistory } from "./resourceHistory"

describe("resource history", () => {
  it("keeps slots and real zeros and splits paths at gaps", () => {
    const file = readResourceHistory({ hosts: [{ index: 0, cpu: [0, 3, null, 5] }] })
    const cpu = file.hosts[0]!.cpu
    expect(cpu).toEqual([0, 3, null, 5])
    expect(trendPaths(cpu)).toHaveLength(2)
    expect(observedRange(cpu)).toEqual([0, 3, 5])
    expect(observedRange([null, 2, 3])).toEqual([2, 2.5, 3])
    expect(observedRange([null])).toBeNull()
  })
})

it("renders different isolated markers and preserves the gaps in dashed strokes", () => {
  const lines = Array.from({ length: 24 }, (_, index) => ({
    label: String(index), values: [1, 2, null, 2], colour: seriesColour(index, false),
  }))
  const svg = renderToStaticMarkup(createElement(Trend, { label: "Fixture", lines }))
  const legend = lines.map(({ colour }) => renderToStaticMarkup(createElement(TrendSwatch, { colour, point: true }))).join("")
  const markers = (markup: string) => [...markup.matchAll(/data-trend-point="" d="([^"]+)"/g)].map((match) => match[1])
  const plotted = markers(svg)
  expect(plotted).toHaveLength(24)
  expect(new Set(plotted.filter((_, index) => index % 6 === 0)).size).toBe(4)
  expect(markers(legend)).toEqual(plotted)
  for (const markup of [svg, legend]) expect(markup.match(/stroke-linecap="butt" stroke-dasharray=/g)).toHaveLength(18)
})
