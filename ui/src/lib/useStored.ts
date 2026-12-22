import { useState } from "react"

function read(key: string): string[] {
  try {
    const value: unknown = JSON.parse(localStorage.getItem(key) ?? "[]")
    return Array.isArray(value) ? value.filter((v) => typeof v === "string") : []
  } catch {
    return []
  }
}

export function useStoredList(key: string) {
  const [list, setList] = useState(() => read(key))
  const save = (next: string[]) => {
    setList(next)
    try {
      localStorage.setItem(key, JSON.stringify(next))
    } catch {
      // Storage can be blocked; the list then lasts until reload.
    }
  }
  return [list, save] as const
}

export function useStoredFlag(key: string) {
  const [on, setOn] = useState(() => {
    try {
      return localStorage.getItem(key) === "true"
    } catch {
      return false
    }
  })
  const set = (next: boolean) => {
    setOn(next)
    try {
      localStorage.setItem(key, String(next))
    } catch {
      // Storage can be blocked; the choice then lasts until reload.
    }
  }
  return [on, set] as const
}
