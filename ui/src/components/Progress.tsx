import { percentDone, type Counts } from "@/model/counts"

/** Share done as a bar; running items are the second part of it. */
export function Progress({ counts, label = "Share done", number = false }: { counts: Counts; label?: string; number?: boolean }) {
  const percent = percentDone(counts)
  const share = (n: number) => `${counts.total ? (n / counts.total) * 100 : 0}%`
  return (
    <div className="flex w-full items-center gap-2">
      <div
        role="progressbar"
        aria-label={label}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={percent ?? 0}
        className="flex h-2 flex-1 overflow-hidden rounded-full bg-foreground/10"
      >
        <div className="bg-state-done" style={{ width: share(counts.done) }} />
        <div className="bg-state-claimed" style={{ width: share(counts.running) }} />
      </div>
      {number && <span className="w-10 text-right text-xs tabular-nums">{percent === null ? "–" : `${percent}%`}</span>}
    </div>
  )
}
