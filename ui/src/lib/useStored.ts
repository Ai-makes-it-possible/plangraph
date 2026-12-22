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

/** The stored text, or null where there is none or storage does not answer. */
export function readStored(key: string): string | null {
  try {
    return stored(key)
  } catch {
    return null
  }
}

export const writeStored = (key: string, value: string) => void write(key, value)

export function dropStored(key: string) {
  unsaved.delete(key)
  try {
    localStorage.removeItem(key)
  } catch {
    // Storage can be blocked; then nothing was stored in it either.
  }
}

/** Every key that starts so, also those storage did not take. */
export function storedKeys(prefix: string): string[] {
  let kept: string[] = []
  try {
    kept = Object.keys(localStorage)
  } catch {
    // Storage can be blocked.
  }
  return [...new Set([...kept, ...unsaved.keys()])].filter((key) => key.startsWith(prefix))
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
