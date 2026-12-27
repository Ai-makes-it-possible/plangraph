import { TriangleAlert } from "lucide-react"
import { secondsSince } from "@/lib/format"
import { useFormats } from "@/lib/locale"
import { useNow } from "@/lib/useNow"

const STALE_AFTER_S = 15 * 60

/** Judge freshness by the last confirmed Keeper read and give the snapshot time separately. */
export function Stamp({ generated, keeperReadAt, headSeq }: { generated: string | null; keeperReadAt: string | null; headSeq: number | null }) {
  const now = useNow()
  const { duration, locale, time } = useFormats()
  const labelTime = (value: string) => locale ? time(value) : value
  const age = secondsSince(keeperReadAt, now)
  const stale = age !== null && age > STALE_AFTER_S
  return (
    <div className="ml-auto flex shrink-0 flex-col items-end text-xs leading-tight">
      <span
        data-testid="data-age"
        data-stale={stale}
        title={keeperReadAt ? `Keeper last read ${labelTime(keeperReadAt)}` : "Keeper read time unknown"}
        className={`flex items-center gap-1 whitespace-nowrap ${stale ? "font-medium text-warn" : "text-muted-foreground"}`}
      >
        {stale && <TriangleAlert className="size-3.5" aria-hidden />}
        {age === null ? "Last check unknown" : `Keeper read ${duration(age)} old`}
      </span>
      <span data-testid="build-stamp" title={generated ? `Plan last changed ${labelTime(generated)}` : "Plan change time unknown"} className="whitespace-nowrap text-muted-foreground/80 max-sm:text-[11px]">
        build {__BUILD__}
        {headSeq !== null && <span className="max-md:hidden"> · plan #{headSeq}</span>}
      </span>
    </div>
  )
}
