import { projectName, type GroupsFile } from "@/data/groups"
import type { Item } from "@/data/plan"
import { day, instant, secondsSince } from "@/lib/format"
import { waitsForOwner } from "./counts"
import { decisionParts, type DecisionParts } from "./decisionParts"
import { indexItems, type ItemIndex } from "./details"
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
  /** What it lacks to be ready, in plain words; empty when it is ready. */
  missing: string[]
}

/** The same rule as in the service, so that no form is shown whose answer it would refuse. */
export const answerable = (item: Item) => waitsForOwner(item) && ["open", "claimed", "in_review"].includes(item.state)

const CHECK_HOURS = 24
/** Followed to what stands behind them, but no work of their own. */
const UNCOUNTED = new Set(["gate", "goal"])

function blockedBy(item: Item, index: ItemIndex): Item[] {
  const seen = new Set([item.key])
  const found: Item[] = []
  const next = [item.key]
  while (next.length) {
    for (const each of index.dependents.get(next.pop()!) ?? []) {
      if (seen.has(each.key) || each.state === "done" || each.state === "cancelled") continue
      seen.add(each.key)
      next.push(each.key)
      if (!UNCOUNTED.has(each.kind ?? "")) found.push(each)
    }
  }
  return found.sort((a, b) => (b.priority ?? 0) - (a.priority ?? 0) || a.key.localeCompare(b.key))
}

function lacks(item: Item, parts: DecisionParts, refs: Ref[], now: number): string[] {
  const { choices } = item
  const options = choices?.options ?? []
  const missing: string[] = []
  if (options.length < 2) missing.push("no options")
  else if (options.length > 4) missing.push("more than 4 options")
  else if (options.some((o) => !o.consequence)) missing.push("an option does not say what it leads to")
  if (!choices?.default && !parts.noDefault) missing.push("no recommendation")
  if (!choices?.blocks) missing.push("does not say what it blocks")
  if (!refs.some((ref) => ref.kind !== "other")) missing.push("no reference")
  if (!parts.live) missing.push("does not say whether it was checked")
  else if (parts.live.read) {
    const age = secondsSince(parts.live.at, now)
    if (age === null) missing.push("does not say whether it was checked")
    else if (age > CHECK_HOURS * 3600) missing.push(`not checked since ${day(parts.live.at)} UTC`)
  }
  return missing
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
    missing: lacks(item, parts, refs, now),
  }
}

/** What waits for the owner: the most blocking first, then the highest priority behind it, the older, the key. */
export function questionsOf(items: Item[], groups: GroupsFile, now: number): Question[] {
  const index = indexItems(items)
  const top = (q: Question) => q.blocked[0]?.priority ?? 0
  const asked = (q: Question) => instant(q.item.createdAt) || Number.MAX_SAFE_INTEGER
  return items
    .filter((item) => waitsForOwner(item) && !groups.projects.get(item.project)?.hidden)
    .map((item) => describeQuestion(item, index, now))
    .sort((a, b) => b.blocked.length - a.blocked.length || top(b) - top(a) || asked(a) - asked(b) || a.item.key.localeCompare(b.item.key))
}

/** The three parts of the page. Only what `waiting` holds is counted in the menu. */
export function sections(questions: Question[], answers: ReadonlyMap<string, unknown> | undefined) {
  const open = questions.filter((q) => !answers?.has(q.item.key))
  return {
    waiting: open.filter((q) => !q.missing.length),
    answered: questions.filter((q) => answers?.has(q.item.key)),
    notReady: open.filter((q) => q.missing.length),
  }
}

export const projectOf = (question: Question, groups: GroupsFile) => projectName(groups, question.item.project)
