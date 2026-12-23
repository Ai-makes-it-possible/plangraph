import { useState } from "react"

/** What storage did not take; it lasts until the page is loaded again. */
const unsaved = new Map<string, string>()

function write(storage: () => Storage, key: string, value: string) {
  try {
    storage().setItem(key, value)
    unsaved.delete(key)
  } catch {
    // Storage can be blocked or full.
    unsaved.set(key, value)
  }
}

// What is unfinished belongs to its tab, so that no tab writes over another's; it lasts over a reload.

/** The stored text, or null where there is none or storage does not answer. */
export function readStored(key: string): string | null {
  try {
    return unsaved.get(key) ?? sessionStorage.getItem(key)
  } catch {
    return null
  }
}

export const writeStored = (key: string, value: string) => write(() => sessionStorage, key, value)

export function dropStored(key: string) {
  unsaved.delete(key)
  try {
    sessionStorage.removeItem(key)
  } catch {
    // Storage can be blocked; then nothing was stored in it either.
  }
}

/** Every key that starts so, also those storage did not take. */
export function storedKeys(prefix: string): string[] {
  let kept: string[] = []
  try {
    kept = Object.keys(sessionStorage)
  } catch {
    // Storage can be blocked.
  }
  return [...new Set([...kept, ...unsaved.keys()])].filter((key) => key.startsWith(prefix))
}

/** A setting, which is the browser's and not the tab's. */
export function useStoredFlag(key: string) {
  const [on, setOn] = useState(() => {
    try {
      return (unsaved.get(key) ?? localStorage.getItem(key)) === "true"
    } catch {
      return false
    }
  })
  const set = (next: boolean) => {
    setOn(next)
    write(() => localStorage, key, String(next))
  }
  return [on, set] as const
}
