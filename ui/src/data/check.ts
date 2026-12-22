export type Raw = Record<string, unknown>

export const isRaw = (value: unknown): value is Raw =>
  typeof value === "object" && value !== null && !Array.isArray(value)

export const raw = (value: unknown): Raw => (isRaw(value) ? value : {})
export const list = (value: unknown): unknown[] => (Array.isArray(value) ? value : [])
export const str = (value: unknown): string | null => (typeof value === "string" && value !== "" ? value : null)
export const num = (value: unknown): number | null =>
  typeof value === "number" && Number.isFinite(value) ? value : null
export const strings = (value: unknown): string[] => list(value).filter((v): v is string => typeof v === "string")

/** A list of the file that may be left out; anything else in its place marks the file as broken. */
export function table(value: unknown): unknown[] {
  if (value === undefined || value === null) return []
  if (!Array.isArray(value)) throw new Error("a table is not a list")
  return value
}

/** The object itself, or an error that marks the file as broken. */
export function need(value: unknown, field: string): Raw {
  if (!isRaw(value) || !Array.isArray(value[field])) throw new Error(`no list "${field}"`)
  return value
}
