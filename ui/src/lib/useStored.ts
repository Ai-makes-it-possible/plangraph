import { useState } from "react"

/** What storage did not take; it lasts until the page is loaded again. */
const unsaved = new Map<string, string>()

const stored = (key: string) => unsaved.get(key) ?? localStorage.getItem(key)

/** False where the browser does not take the value. */
function write(key: string, value: string): boolean {
  try {
    localStorage.setItem(key, value)
    unsaved.delete(key)
    return true
  } catch {
    // Storage can be blocked or full.
    unsaved.set(key, value)
    return false
  }
}

export function useStoredFlag(key: string) {
  const [on, setOn] = useState(() => {
    try {
      return stored(key) === "true"
    } catch {
      return false
    }
  })
  const set = (next: boolean) => {
    setOn(next)
    write(key, String(next))
  }
  return [on, set] as const
}
