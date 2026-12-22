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

/** Whether the browser takes what is stored under `key`, asked by writing back what is there. */
function keeps(key: string): boolean {
  if (unsaved.has(key)) return false
  try {
    localStorage.setItem(key, localStorage.getItem(key) ?? "[]")
    return true
  } catch {
    return false
  }
}

function read(key: string): string[] {
  try {
    const value: unknown = JSON.parse(stored(key) ?? "[]")
    return Array.isArray(value) ? value.filter((v) => typeof v === "string") : []
  } catch {
    return []
  }
}

export function useStoredList(key: string) {
  const [list, setList] = useState(() => read(key))
  const [kept, setKept] = useState(() => keeps(key))
  const save = (next: string[]) => {
    setList(next)
    setKept(write(key, JSON.stringify(next)))
  }
  return [list, save, kept] as const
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
