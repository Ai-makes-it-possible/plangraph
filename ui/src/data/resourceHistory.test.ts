import { describe, expect, it } from "vitest"
import { trendPaths } from "@/components/Trend"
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
