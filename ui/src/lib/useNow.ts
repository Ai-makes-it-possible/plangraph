import { useEffect, useState } from "react"

/** The clock, refreshed often enough for ages in minutes. */
export function useNow(everyMs = 20_000) {
  const [now, setNow] = useState(Date.now)
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), everyMs)
    return () => clearInterval(timer)
  }, [everyMs])
  return now
}
