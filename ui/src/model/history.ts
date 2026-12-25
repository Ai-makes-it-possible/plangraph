import { chosenWords, type Answer, type Recorded } from "@/data/owner"
import type { Item, ItemState } from "@/data/plan"
import { instant } from "@/lib/format"
import { isClosed, isOwners, isRule, isTask } from "./counts"

/** A question or task of the owner that was answered, done or cancelled. */
export interface Past {
  key: string
  project: string
  title: string
  /** Null for a saved answer whose key the plan does not hold. */
  item: Item | null
  /** The answer saved on the page. */
  saved: Answer | null
  /** A saved answer is there that this page cannot read. */
  unreadable: boolean
  answer: string | null
  decision: string | null
  note: string | null
  /** The time of the saved answer, else of the end of the item, else of its last change. */
  when: { label: "Answered" | "Cancelled" | "Done" | "Last changed"; at: string } | null
  /** When it was asked. */
  asked: string | null
  /** Who recorded the answer that the plan holds, and when. */
  by: string | null
  recordedAt: string | null
  task: boolean
  state: ItemState | null
  /** What a search looks in. */
  words: string
}

/** Closed and marked as the owner's, or answered in the chat and no longer asked. */
const isPast = (item: Item) =>
  (isClosed(item) && (item.operator || item.kind === "question" || item.kind === "operator_task")) || (item.answer !== null && !isOwners(item))

function when(item: Item | null, saved: Answer | null, recorded: Recorded | undefined): Past["when"] {
  if (saved) return { label: "Answered", at: saved.at }
  if (item?.answer && recorded?.answered) return { label: "Answered", at: recorded.answered.at }
  if (item?.state === "cancelled" && recorded?.cancelled) return { label: "Cancelled", at: recorded.cancelled.at }
  if (item?.doneAt) return { label: "Done", at: item.doneAt }
  return item?.updatedAt ? { label: "Last changed", at: item.updatedAt } : null
}

function entry(key: string, item: Item | null, saved: Answer | null, unreadable: boolean, recorded: Recorded | undefined): Past {
  const answer = item?.answer?.text ?? null
  const note = item?.note ?? null
  const title = item?.title || key
  return {
    key,
    project: item?.project ?? key.slice(0, key.indexOf(":")),
    title,
    item,
    saved,
    unreadable,
    answer,
    decision: item?.answer?.decision ?? null,
    note,
    when: when(item, saved, recorded),
    asked: item?.createdAt ?? null,
    by: (answer && recorded?.answered?.by) || null,
    recordedAt: (answer && recorded?.answered?.at) || null,
    task: !!item && isTask(item),
    state: item?.state ?? null,
    words: [title, key, saved ? chosenWords(saved) : "", answer, note].join("\n").toLowerCase(),
  }
}

/** Newest first; what names no time comes last. */
export function historyOf(
  items: Item[],
  answers: Map<string, Answer> | undefined,
  unreadable: ReadonlyMap<string, number>,
  recorded: ReadonlyMap<string, Recorded> = new Map(),
): Past[] {
  const saved = new Set([...(answers?.keys() ?? []), ...unreadable.keys()])
  const byKey = new Map(items.map((item) => [item.key, item]))
  const keys = new Set([...items.filter(isPast).map((item) => item.key), ...saved])
  // A rule is in force: the page lists it nowhere, whatever else holds for it.
  const rules = new Set(items.filter(isRule).map((item) => item.key))
  return [...keys]
    .filter((key) => !rules.has(key))
    .map((key) => entry(key, byKey.get(key) ?? null, answers?.get(key) ?? null, unreadable.has(key), recorded.get(key)))
    .map((past) => ({ past, at: instant(past.when?.at ?? null) || 0 }))
    .sort((a, b) => b.at - a.at || a.past.key.localeCompare(b.past.key))
    .map(({ past }) => past)
}

export interface Narrowing {
  project: string | null
  /** Only what is at most this many days old; null for all. */
  days: number | null
  query: string
}

export function narrow(past: Past[], { project, days, query }: Narrowing, now: number): Past[] {
  const sought = query.trim().toLowerCase()
  const since = days === null ? null : now - days * 86_400_000
  return past.filter(
    (each) =>
      (project === null || each.project === project) && (since === null || instant(each.when?.at ?? null) >= since) && (!sought || each.words.includes(sought)),
  )
}

/**
 * Whether a text of the plan says only what was saved: it is the one chosen option id and no words
 * were added. The plan has no field for an option id, so nothing else is taken as the same.
 */
export const saysOnly = (saved: Answer, text: string) => !saved.text && saved.options.length === 1 && text.trim() === saved.options[0]
