import { TriangleAlert } from "lucide-react"
import { duration, secondsSince } from "@/lib/format"
import { useNow } from "@/lib/useNow"

const STALE_AFTER_S = 15 * 60

export function Stamp({ generated, headSeq }: { generated: string | null; headSeq: number | null }) {
  const age = secondsSince(generated, useNow())
  const stale = age !== null && age > STALE_AFTER_S
  return (
    <div className="ml-auto flex shrink-0 flex-col items-end text-xs leading-tight">
      <span
        data-testid="data-age"
        data-stale={stale}
        title={generated ?? "the plan has no time stamp"}
        className={`flex items-center gap-1 whitespace-nowrap ${stale ? "font-medium text-warn" : "text-muted-foreground"}`}
      >
        {stale && <TriangleAlert className="size-3.5" aria-hidden />}
        {age === null ? "data age unknown" : `data ${duration(age)} old`}
      </span>
      <span data-testid="build-stamp" className="whitespace-nowrap text-muted-foreground/80 max-sm:text-[11px]">
        build {__BUILD__}
        {headSeq !== null && <span className="max-md:hidden"> · plan #{headSeq}</span>}
      </span>
    </div>
  )
}
