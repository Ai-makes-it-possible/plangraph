import type { Loaded } from "@/data/load"
import { hrefOf } from "@/lib/route"
import { reasonWords, stateWords } from "@/model/now"
import type { BatchesFile, BatchStage, BatchStep } from "@/model/nowBatches"

const LABELS: Record<BatchStage, string> = {
  pick: "Pick", admission: "Place and claim", write: "Write and check", review: "Review",
  land: "Land", install: "Install and watch", close: "Close", shown: "Shown",
}
const CLOCK = new Intl.DateTimeFormat(undefined, {
  month: "short", day: "numeric", hour: "numeric", minute: "2-digit", timeZone: "UTC", timeZoneName: "short",
})
const PROOF_LINK = "flex min-h-10 items-center text-sm font-medium underline underline-offset-4"

/** Show the owner projection when access is granted, including any publication gaps. */
export function BatchList({ batches }: { batches: Loaded<BatchesFile> | undefined }) {
  if (!batches || (!batches.ok && (batches.reason === "missing" || batches.status === 401 || batches.status === 403))) return null
  return (
    <section aria-labelledby="now-batches" className="min-w-0 space-y-2">
      <h2 id="now-batches" className="text-base font-semibold">Batches</h2>
      {!batches.ok ? (
        <p className="text-sm text-muted-foreground">The batch records could not be read.</p>
      ) : (
        <>
          {batches.data.reason && <p className="text-sm text-warn">{batches.data.reason}</p>}
          {batches.data.omitted > 0 && (
            <p className="text-sm text-warn">{batches.data.omitted} {batches.data.omitted === 1 ? "batch" : "batches"} left out because of the publication size limit.</p>
          )}
          {!batches.data.batches.length && !batches.data.reason && !batches.data.omitted && <p className="text-sm text-muted-foreground">No recorded batches in the last 48 hours.</p>}
          {batches.data.batches.map((batch) => (
            <article key={batch.id} aria-label={batch.id} className="min-w-0 rounded-lg border bg-card p-3">
              <div className="mb-2 flex min-w-0 flex-wrap items-baseline gap-x-3 gap-y-1 [overflow-wrap:anywhere]">
                <h3 className="text-sm font-semibold">{batch.id}</h3>
                <span className="text-sm text-muted-foreground">{batch.computer || "Writer computer unavailable"}</span>
                {batch.items.map((item) => <a key={item} href={hrefOf({ page: "item", key: item })} className={PROOF_LINK}>{item}</a>)}
              </div>
              <ol className="grid min-w-0 grid-cols-1 gap-2 sm:grid-cols-2 lg:grid-cols-4">
                {batch.steps.map((step) => <BatchMilestone key={step.step} step={step} firstBroken={step === batch.steps.find((stage) => stage.state === "broken")} />)}
              </ol>
            </article>
          ))}
        </>
      )}
    </section>
  )
}

/** Use distinct text and styling for missing, waiting and broken proof. */
function BatchMilestone({ step, firstBroken }: { step: BatchStep; firstBroken: boolean }) {
  const title = LABELS[step.step]
  const status = step.state === "broken" ? "text-destructive" : step.state === "waiting" ? "text-warn" : step.state === "missing" ? "text-muted-foreground" : "text-foreground"
  const time = step.at === null ? null : new Date(step.at * 1000)
  return (
    <li className={`min-w-0 rounded-md border px-2 py-1.5 [overflow-wrap:anywhere] ${step.state === "missing" ? "border-dashed" : ""}`}>
      <div className="flex flex-wrap items-baseline justify-between gap-x-2 text-sm">
        <span className="font-medium">{title}</span>
        <span className={status}>{stateWords(step.state)}</span>
      </div>
      {firstBroken && <p className="text-xs text-destructive">First broken stage</p>}
      {time && <time dateTime={time.toISOString()} className="text-xs text-muted-foreground">{CLOCK.format(time)}</time>}
      {step.reason && step.state !== "done" && <p className="text-xs">{reasonWords(step.reason, true)}</p>}
      {step.link && <a href={step.link} className={PROOF_LINK}>{title} proof</a>}
      {step.incident && <a href={step.incident} className={PROOF_LINK}>{title} incident</a>}
      {step.proofs.map((proof, index) => proof.link
        ? <a key={index} href={proof.link} className={PROOF_LINK}>{proof.line}</a>
        : <p key={index} className="text-xs">{proof.line}</p>)}
    </li>
  )
}
