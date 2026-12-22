/** A span of time in the largest sensible unit. */
export function duration(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds))
  if (s < 60) return `${s} s`
  if (s < 3600) return `${Math.floor(s / 60)} min`
  if (s < 48 * 3600) return `${Math.floor(s / 3600)} h ${Math.floor((s % 3600) / 60)} min`
  return `${Math.floor(s / 86400)} days`
}

/** How far two clocks may differ. */
const SKEW_S = 120

/** Seconds between a time stamp and now; null when there is no readable stamp, or it lies ahead. */
export function secondsSince(stamp: string | null, now: number): number | null {
  const at = stamp ? Date.parse(stamp) : Number.NaN
  const seconds = (now - at) / 1000
  return Number.isNaN(at) || seconds < -SKEW_S ? null : Math.max(0, seconds)
}

export function day(stamp: string | null): string | null {
  return stamp && !Number.isNaN(Date.parse(stamp)) ? stamp.slice(0, 16).replace("T", " ") : null
}

export function bytes(value: number): string {
  if (value >= 1e12) return `${(value / 1e12).toFixed(1)} TB`
  if (value >= 1e9) return `${(value / 1e9).toFixed(1)} GB`
  return `${Math.round(value / 1e6)} MB`
}

export const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`
