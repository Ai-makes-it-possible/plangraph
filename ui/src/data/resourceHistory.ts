import { isRaw, num, raw, str, table } from "./check"

export interface HostHistory {
  index: number
  host: string | null
  cpu: (number | null)[]
  memory: (number | null)[]
  disks: { index: number; values: (number | null)[] }[]
}

/** Keep null slots in their original positions and cap the work per series. */
const samples = (value: unknown) => table(value).slice(0, 288).map(num)

/** Parse the named projection, retaining the index for releases that predate host names. */
export function readResourceHistory(value: unknown) {
  const file = raw(value)
  if (!isRaw(value) || (!Array.isArray(file.hosts) && !str(file.reason))) throw new Error("invalid resource history")
  return {
    generated: str(file.generated_at),
    reason: str(file.reason),
    hosts: table(file.hosts).flatMap((host): HostHistory[] => {
      const row = raw(host)
      const index = num(row.index)
      if (index === null) return []
      const disks = table(row.disks).flatMap((disk) => {
        const d = raw(disk)
        const at = num(d.index)
        return at === null ? [] : [{ index: at, values: samples(d.values) }]
      })
      return [{ index, host: str(row.host), cpu: samples(row.cpu), memory: samples(row.memory), disks }]
    }),
  }
}

/** Summarize observations only, keeping a measured zero and averaging the two middle values. */
export function observedRange(values: readonly (number | null)[]) {
  const sorted = values.filter((value): value is number => value !== null).sort((a, b) => a - b)
  if (!sorted.length) return null
  const mid = Math.floor(sorted.length / 2)
  return [sorted[0]!, (sorted[mid]! + sorted[Math.floor((sorted.length - 1) / 2)]!) / 2, sorted.at(-1)!] as const
}
