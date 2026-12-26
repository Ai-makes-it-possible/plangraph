import { createContext, useContext } from "react"
import { instant, stamp } from "./format"

export const Locale = createContext<string | undefined>(undefined)

/** An absent or unsupported saved locale keeps the page's usual formats. */
export function supportedLocale(value: string | null): string | undefined {
  if (!value) return undefined
  try {
    return Intl.DateTimeFormat.supportedLocalesOf(value)[0]
  } catch {
    return undefined
  }
}

/** Format numbers and absolute timestamps for a supported profile language. */
export function formats(locale?: string) {
  return {
    number: (value: number) => locale ? Intl.NumberFormat(locale).format(value) : String(value),
    time: (value: string) => locale && Number.isFinite(instant(value))
      ? `${Intl.DateTimeFormat(locale, { dateStyle: "medium", timeStyle: "short", timeZone: "UTC" }).format(instant(value))} UTC`
      : stamp(value),
  }
}

/** Take the formatters from the current login's profile. */
export function useFormats() {
  return formats(useContext(Locale))
}
