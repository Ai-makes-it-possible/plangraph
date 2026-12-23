import { isRaw, need, num, raw, str, strings, table } from "./check"

export const WAITS_FOR = [
  "in_queue",
  "draft",
  "conflict",
  "check_failed",
  "finding_open",
  "review_missing",
  "checks_running",
  "decision_missing",
  "unknown",
] as const
export type WaitsFor = (typeof WAITS_FOR)[number]

export interface PullRequest {
  number: number
  title: string
  url: string | null
  author: string | null
  items: string[]
  openedAt: string | null
  updatedAt: string | null
  waitsFor: WaitsFor
  detail: string | null
  queuePosition: number | null
  /** The publisher could not read all of its items. */
  itemsIncomplete: boolean
}

/** A warning about the whole file. */
export interface PullsWarning {
  code: string
  count: number | null
}

export interface PullsFile {
  generatedAt: string | null
  repository: string | null
  lastGoodAt: string | null
  error: string | null
  pullRequests: PullRequest[]
  warnings: PullsWarning[]
  /** Entries that are skipped because they cannot be used. */
  unreadable: number
}

const REPOSITORY = /^[A-Za-z0-9][\w.-]*\/[A-Za-z0-9][\w.-]*$/

/** A link only to the pull request of that number in the repository the file names. */
export function pullUrl(value: unknown, repository: string | null, number: number): string | null {
  const url = str(value)
  if (!url || !repository || !REPOSITORY.test(repository)) return null
  return url.toLowerCase() === `https://github.com/${repository}/pull/${number}`.toLowerCase() ? url : null
}

export function readPulls(value: unknown): PullsFile {
  const file = need(value, "pull_requests")
  if (file.schema !== 1) throw new Error("unknown schema")
  const repository = str(file.repository)
  let unreadable = 0
  const warnings = table(file.warnings).map(raw)
  const incomplete = new Set(warnings.filter((w) => w.code === "incomplete_items").map((w) => num(w.number)))
  const pullRequests = table(file.pull_requests).flatMap((p) => {
    const number = isRaw(p) ? num(p.number) : null
    if (!isRaw(p) || number === null) {
      unreadable++
      return []
    }
    return {
      number,
      title: str(p.title) ?? "",
      url: pullUrl(p.url, repository, number),
      author: str(p.author),
      items: strings(p.items),
      openedAt: str(p.opened_at),
      updatedAt: str(p.updated_at),
      waitsFor: WAITS_FOR.find((w) => w === p.waits_for) ?? "unknown",
      detail: str(p.detail) ?? (num(p.detail) === null ? null : String(p.detail)),
      queuePosition: num(p.queue_position),
      itemsIncomplete: incomplete.has(number),
    }
  })
  return {
    generatedAt: str(file.generated_at),
    repository,
    lastGoodAt: str(file.last_good_at),
    error: str(file.error),
    pullRequests,
    warnings: warnings.flatMap((w) => {
      const code = str(w.code)
      return code && code !== "incomplete_items" ? [{ code, count: num(w.count) }] : []
    }),
    unreadable,
  }
}
