import type { PullRequest, PullsWarning, WaitsFor } from "@/data/pulls"
import { instant, plural } from "@/lib/format"

/** In the order shown: what needs a person first, then what moves by itself. */
export const REASON_GROUPS: { waitsFor: WaitsFor; title: string }[] = [
  { waitsFor: "decision_missing", title: "Waits for a decision" },
  { waitsFor: "check_failed", title: "A check failed" },
  { waitsFor: "finding_open", title: "A finding is open" },
  { waitsFor: "conflict", title: "Conflict with main" },
  { waitsFor: "review_missing", title: "A review is missing" },
  { waitsFor: "unknown", title: "Reason unknown" },
  { waitsFor: "draft", title: "Draft" },
  { waitsFor: "checks_running", title: "Checks are running" },
  { waitsFor: "in_queue", title: "In the queue" },
]

/** The reason as the file gives it, with its detail; the page works out none itself. */
export function reasonText({ waitsFor, detail, queuePosition }: PullRequest): string {
  const title = REASON_GROUPS.find((g) => g.waitsFor === waitsFor)!.title
  const more = (text: string) => (detail === null ? text : `${text}: ${detail}`)
  if (waitsFor === "in_queue") {
    if (queuePosition === null) return more("Waits in the queue")
    const text = `Waits in the queue at place ${queuePosition}`
    // The publisher's detail of a queued one is its place again.
    return detail === String(queuePosition) ? text : more(text)
  }
  if (waitsFor === "checks_running") return detail === null ? title : `${title} (${detail})`
  if (waitsFor === "finding_open" && detail !== null && /^\d+$/.test(detail)) {
    return `${plural(Number(detail), "finding")} ${detail === "1" ? "is" : "are"} open`
  }
  return more(title)
}

/** In plain words; a warning the page does not know, as it is named. */
export function warningText({ code, count }: PullsWarning): string {
  if (code !== "unreadable_run_records") return code.replaceAll("_", " ")
  const records = count === null ? "Some run records" : plural(count, "run record")
  return `${records} could not be read, so a review may be missing below.`
}

/** One of unknown age stands behind the others. */
const since = (p: PullRequest) => (Number.isNaN(instant(p.openedAt)) ? Infinity : instant(p.openedAt))

export function groupPulls(pulls: PullRequest[]) {
  return REASON_GROUPS.map((group) => ({
    ...group,
    pulls: pulls
      .filter((p) => p.waitsFor === group.waitsFor)
      // The queue by place, everything else oldest first.
      .sort((a, b) => (a.queuePosition ?? Infinity) - (b.queuePosition ?? Infinity) || (since(a) - since(b)) || a.number - b.number),
  })).filter((g) => g.pulls.length > 0)
}
