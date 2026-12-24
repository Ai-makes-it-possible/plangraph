import { projectName, type GroupsFile } from "@/data/groups"
import type { Item } from "@/data/plan"
import { instant, plural, SKEW_S } from "@/lib/format"
import { hasOptions, isClosed, isOwners, isRule, isTask, waitsForOwner } from "./counts"
import { decisionParts, type DecisionParts, type Live } from "./decisionParts"
import { indexItems, type ItemIndex } from "./details"
import { readGuide, type Guide } from "./guide"
import { namedRefs, parseRef, type Ref } from "./refs"

/** An item as a question to the owner. */
export interface Question {
  item: Item
  parts: DecisionParts
  /** Unfinished items that cannot be done before this one, the most important first. */
  blocked: Item[]
  refs: Ref[]
  /** Several options may be chosen. */
  multiple: boolean
  /** What an asked question does not say, each to read after "This question does not". */
  unsaid: string[]
  /** Why it is not asked yet; null when it is asked or not the owner's. */
  later: string | null
  /** The text of a task as a guide; null for a question. */
  guide: Guide | null
}

/** The same rule as in the service, so that no form is shown whose answer it would refuse. */
export const answerable = (item: Item) => isOwners(item) && item.kind !== "decision" && ["open", "claimed", "in_review"].includes(item.state)

/** Followed to what stands behind them, but no work of their own. */
const UNCOUNTED = new Set(["gate", "goal"])

function blockedBy(item: Item, index: ItemIndex): Item[] {
  if (isClosed(item)) return []
  const seen = new Set([item.key])
  const found: Item[] = []
  const next = [item.key]
  while (next.length) {
    for (const each of index.dependents.get(next.pop()!) ?? []) {
      if (seen.has(each.key) || isClosed(each) || isRule(each)) continue
      seen.add(each.key)
      next.push(each.key)
      if (!UNCOUNTED.has(each.kind ?? "")) found.push(each)
    }
  }
  return found.sort((a, b) => (b.priority ?? 0) - (a.priority ?? 0) || a.key.localeCompare(b.key))
}

/** When the state was last checked, in words; `old` from a day on. Null where the line cannot be read. */
export function checked(live: Live | null, now: number): { words: string; old: boolean } | null {
  if (!live) return null
  if (!live.read) return { words: "Not checked in the running system.", old: false }
  const at = instant(live.at)
  // A time ahead of now, and one that cannot be read, say nothing.
  if (!(at <= now)) return null
  const age = Math.floor((now - at) / 1000)
  const span =
    age < 3600 ? plural(Math.floor(age / 60), "minute") : age < 86_400 ? plural(Math.floor(age / 3600), "hour") : plural(Math.floor(age / 86_400), "day")
  return { words: `Checked ${age < 60 ? "just now" : `${span} ago`}: ${live.source}`, old: age >= 86_400 }
}

export type Mark = "recommended" | "taken without an answer"

/** What is said beside an option: what is advised, and what happens without an answer. */
export function marks({ item, parts }: Pick<Question, "item" | "parts">, option: string): Mark[] {
  const found: Mark[] = []
  if (parts.recommended === option) found.push("recommended")
  if (item.choices?.default === option) found.push("taken without an answer")
  return found
}

function unsaidBy(item: Item, parts: DecisionParts, refs: Ref[], now: number): string[] {
  const options = item.choices?.options ?? []
  const unsaid: string[] = []
  const { recommended } = parts
  if (recommended !== null && !options.some((o) => o.id === recommended)) unsaid.push("recommend one of its options")
  if (recommended === null && !item.choices?.default && !parts.noDefault) unsaid.push("name a recommendation")
  if (options.some((o) => !o.consequence)) unsaid.push("say what each option leads to")
  if (!item.choices?.blocks) unsaid.push("say what it holds up")
  if (!refs.some((ref) => ref.kind !== "other")) unsaid.push("name a reference")
  if (!checked(parts.live, now)) unsaid.push("say whether it was checked")
  return unsaid
}

function laterReason(item: Item, index: ItemIndex): string {
  const open = item.waitsOn === null ? undefined : index.byKey.get(item.waitsOn)
  if (open) return `Waits for ${open.title || open.id}`
  return isTask(item) && item.state === "in_review" ? "In review" : "Not asked yet"
}

export function describeQuestion(item: Item, index: ItemIndex, now: number): Question {
  const parts = decisionParts(item.description)
  const written = item.choices?.refs ?? (parts.refs.length ? parts.refs : null)
  const refs = written
    ? written.map((text) => parseRef(text, item.project))
    : namedRefs(`${item.title}\n${parts.body}`, item.project, (key) => key !== item.key && index.byKey.has(key))
  return {
    item,
    parts,
    blocked: blockedBy(item, index),
    refs,
    multiple: item.choices?.multiple ?? parts.several,
    // What is only to be done has nothing to choose from that could lack a part.
    unsaid: waitsForOwner(item) && hasOptions(item) ? unsaidBy(item, parts, refs, now) : [],
    guide: isTask(item) ? readGuide(parts.body) : null,
    later: isOwners(item) && !waitsForOwner(item) ? laterReason(item, index) : null,
  }
}

/** The item keys an answer is saved for. */
interface Keys {
  has(key: string): boolean
  keys(): Iterable<string>
}

/**
 * What is the owner's, asked or not, and what the owner has answered, also in hidden projects: deadlines that are not over first, the
 * earliest first; then by project; inside one the most blocking, the highest priority behind it, the older, the key.
 */
export function questionsOf(items: Item[], now: number, projects: readonly string[], answers?: Keys): Question[] {
  const index = indexItems(items)
  /** The deadline while it is not over; every other question comes after all of those. */
  const due = ({ item }: Question) => {
    const by = item.choices?.deadline
    return by && !isOver(by, now) ? by : "9999-99-99"
  }
  const place = new Map(projects.map((name, i) => [name, i]))
  const rank = ({ item }: Question) => place.get(item.project) ?? place.size
  const top = (q: Question) => q.blocked[0]?.priority ?? 0
  const asked = (q: Question) => instant(q.item.createdAt) || Number.MAX_SAFE_INTEGER
  return items
    .filter((item) => isOwners(item) || answers?.has(item.key))
    .map((item) => describeQuestion(item, index, now))
    .sort((a, b) => due(a).localeCompare(due(b)) || rank(a) - rank(b) || b.blocked.length - a.blocked.length || top(b) - top(a) || asked(a) - asked(b) || a.item.key.localeCompare(b.item.key))
}

/** A day is over once it has passed in UTC. */
export const isOver = (deadline: string, now: number) => deadline < new Date(now).toISOString().slice(0, 10)

/**
 * What happens when the owner does not answer, as a sentence and shorter for the list; null when the
 * question does not say. `readAt`: when the saved answers, which hold none for it, were last read.
 * Only a read begun after the deadline, with the allowance for clocks, shows that no answer came by then.
 */
export function unanswered({ item, parts }: Question, readAt: number | null): { sentence: string; short: string } | null {
  const { choices } = item
  const taken = choices?.options.find((option) => option.id === choices.default)?.label
  if (!taken) return parts.noDefault ? { sentence: `Without your answer: ${parts.noDefault}`, short: `If you do not answer: ${parts.noDefault}` } : null
  const by = choices!.deadline
  if (!by) return { sentence: `Without your answer: ${taken}.`, short: `If you do not answer: ${taken}` }
  if (readAt !== null && isOver(by, readAt - SKEW_S * 1000)) {
    return { sentence: `No answer came by ${by}, so this was taken: ${taken}. You can still change it.`, short: `Taken after ${by}: ${taken}` }
  }
  return { sentence: `Without your answer by ${by}: ${taken}.`, short: `If you do not answer by ${by}: ${taken}` }
}

/**
 * The parts of the page: asked, tasks that wait but have no guide, answered, and the owner's but not asked.
 * Only `waiting` is counted in the menu. Whatever has a saved answer is in `answered`, or in `gone` when the plan has no item for it.
 */
export function sections(questions: Question[], answers: Keys | undefined, reminders: ReadonlyMap<string, string> = new Map()) {
  const open = questions.filter((q) => !answers?.has(q.item.key))
  const listed = new Set(questions.map((q) => q.item.key))
  const day = (q: Question) => reminders.get(q.item.key)!
  const reminded = open.filter((q) => !isClosed(q.item) && reminders.has(q.item.key)).sort((a, b) => day(a).localeCompare(day(b)))
  const others = open.filter((q) => !reminded.includes(q))
  const waits = others.filter((q) => waitsForOwner(q.item))
  const unguided = (q: Question) => q.guide?.steps === 0
  return {
    gone: [...(answers?.keys() ?? [])].filter((key) => !listed.has(key)),
    waiting: waits.filter((q) => !unguided(q)),
    unguided: waits.filter(unguided),
    answered: questions.filter((q) => answers?.has(q.item.key) && !isRule(q.item)),
    later: others.filter((q) => !waitsForOwner(q.item)),
    /** Put off until a day that has not come; the earliest first. */
    reminded,
  }
}

/** The calendar day of the browser, as `YYYY-MM-DD`. */
export function localDay(now: number): string {
  const at = new Date(now)
  const two = (n: number) => String(n).padStart(2, "0")
  return `${at.getFullYear()}-${two(at.getMonth() + 1)}-${two(at.getDate())}`
}

/** The reminders whose day has not come, by item key. */
export function reminders(later: ReadonlyMap<string, { day: string }> | undefined, now: number): Map<string, string> {
  const today = localDay(now)
  return new Map([...(later ?? [])].flatMap(([key, { day }]): [string, string][] => (day > today ? [[key, day]] : [])))
}

export const projectOf = (question: Question, groups: GroupsFile) => projectName(groups, question.item.project)
