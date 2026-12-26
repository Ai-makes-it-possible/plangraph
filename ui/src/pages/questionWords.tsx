import { instant, plural } from "@/lib/format"
import { useFormats } from "@/lib/locale"
import { isOver, type checked } from "@/model/questions"

export function age(createdAt: string | null, now: number, count: (value: number, label: string) => string = plural): string | null {
  const days = Math.floor((now - instant(createdAt)) / 86_400_000)
  if (Number.isNaN(days)) return null
  return days < 1 ? "asked today" : `${count(days, "day")} old`
}

export function Deadline({ day, now }: { day: string | null; now: number }) {
  const { date } = useFormats()
  if (!day) return null
  const over = isOver(day, now)
  return <span className={over ? "font-medium text-warn" : undefined}>{`Deadline ${date(day) ?? day}${over ? ", over" : ""}`}</span>
}

/** The age of the last check in words; in the warning colour once it is old. */
export function Checked({ check }: { check: NonNullable<ReturnType<typeof checked>> }) {
  return (
    <span data-testid="checked" className={`block text-xs [overflow-wrap:anywhere] ${check.old ? "text-warn" : "text-muted-foreground"}`}>
      {check.words}
    </span>
  )
}
