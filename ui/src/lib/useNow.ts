import { useEffect, useState } from "react"

/** The clock, refreshed often enough for ages in minutes, and whenever `of` changes. */
export function useNow(everyMs = 20_000, of?: unknown) {
  const [now, setNow] = useState(Date.now)
  useEffect(() => {
    setNow(Date.now())
    const timer = setInterval(() => setNow(Date.now()), everyMs)
    return () => clearInterval(timer)
  }, [everyMs, of])
  return now
}
