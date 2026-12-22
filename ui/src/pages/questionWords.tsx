import { instant, plural } from "@/lib/format"

export function age(createdAt: string | null, now: number): string | null {
  const days = Math.floor((now - instant(createdAt)) / 86_400_000)
  if (Number.isNaN(days)) return null
  return days < 1 ? "asked today" : `${plural(days, "day")} old`
}

/** A day is over once it has passed in UTC. */
export function Deadline({ day, now }: { day: string | null; now: number }) {
  if (!day) return null
  const over = day < new Date(now).toISOString().slice(0, 10)
  return <span className={over ? "font-medium text-warn" : undefined}>{`Deadline ${day}${over ? ", over" : ""}`}</span>
}
