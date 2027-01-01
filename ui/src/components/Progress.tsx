import type { ReactNode } from "react"
import { percentDone, type Counts } from "@/model/counts"
import { useFormats } from "@/lib/locale"

/** The four counts with their words, in one order everywhere. */
export const PARTS = [
  ["done", "done", "bg-state-done"],
  ["running", "in work", "bg-state-claimed"],
  ["waiting", "waiting", "bg-muted-foreground/45"],
  ["missing", "missing", "border border-foreground/30 bg-foreground/10"],
] as const

export const countsText = (c: Counts, format: (n: number) => string = String) =>
  PARTS.map(([key, word]) => `${format(c[key])} ${word}`).join(" · ")

/** Draw a determinate bar with shared styling and an accessible value. */
export function ProgressBar({ label, value, text, children }: { label: string; value: number; text: string; children: ReactNode }) {
  return (
    <div role="progressbar" aria-label={label} aria-valuemin={0} aria-valuemax={100} aria-valuenow={value}
      aria-valuetext={text} className="flex h-2 flex-1 overflow-hidden rounded-full bg-foreground/10">
      {children}
    </div>
  )
}

/** Share done as a bar; then what is in work, then what waits, and the missing rest stays empty. */
export function Progress({ counts, label = "Share done", number = false, doneOnly = false }: { counts: Counts; label?: string; number?: boolean; doneOnly?: boolean }) {
  const { number: format } = useFormats()
  const percent = percentDone(counts)
  const share = (n: number) => `${counts.total ? (n / counts.total) * 100 : 0}%`
  return (
    <div className="flex w-full items-center gap-2">
      <ProgressBar label={label} value={percent ?? 0} text={countsText(counts, format)}>
        <div className="bg-state-done" style={{ width: share(counts.done) }} />
        {!doneOnly && <div className="bg-state-claimed" style={{ width: share(counts.running) }} />}
        {!doneOnly && <div className="bg-muted-foreground/45" style={{ width: share(counts.waiting) }} />}
      </ProgressBar>
      {number && <span className="w-10 text-right text-sm tabular-nums">{percent === null ? "–" : `${format(percent)}%`}</span>}
    </div>
  )
}
