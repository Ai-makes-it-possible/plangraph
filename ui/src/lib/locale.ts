import { createContext, useContext } from "react"
import { basicNumber, day, duration, instant, plural, stamp } from "./format"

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
  const integer = new Intl.NumberFormat(locale)
  const decimal = locale && new Intl.NumberFormat(locale, { minimumFractionDigits: 1, maximumFractionDigits: 1 })
  const number = (value: number, digits?: number) => {
    const format = digits === 1 ? decimal : integer
    return format ? format.format(value) : basicNumber(value, digits)
  }
  const measure = new Intl.NumberFormat(locale, { maximumFractionDigits: 2 }).format
  const calendar = locale && new Intl.DateTimeFormat(locale, { dateStyle: "medium", timeZone: "UTC" })
  const clock = locale && new Intl.DateTimeFormat(locale, { dateStyle: "medium", timeStyle: "short", timeZone: "UTC" })
  const date = (value: string | null) => {
    const at = instant(value)
    if (!value || !locale || !Number.isFinite(at)) return day(value)
    const format = /^\d{4}-\d\d-\d\d$/.test(value) ? calendar : clock
    return format ? format.format(at) : day(value)
  }
  return {
    locale,
    number,
    measure,
    significant: new Intl.NumberFormat(locale, { maximumSignificantDigits: 3 }).format,
    axisDate: new Intl.DateTimeFormat(locale ?? "en-GB", { day: "numeric", month: "short", timeZone: "UTC" }).format,
    axisTime: new Intl.DateTimeFormat(locale ?? "en-GB", { hour: "2-digit", minute: "2-digit", timeZone: "UTC" }).format,
    date,
    time: (value: string) => locale && Number.isFinite(instant(value)) ? `${date(value)} UTC` : stamp(value),
    duration: (seconds: number) => duration(seconds, number),
    plural: (n: number, one: string, many?: string) => plural(n, one, many, number),
  }
}

export const Locale = createContext(formats())

/** Take the formatters from the current login's profile. */
export function useFormats() {
  return useContext(Locale)
}
