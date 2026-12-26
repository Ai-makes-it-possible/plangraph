import { isDay, isDecisionId, type DecisionRecord, type Item, type PlanFile } from "@/data/plan"
import { day, instant } from "@/lib/format"
import type { DecisionFilters } from "@/lib/route"

export interface Decision {
  id: string
  text: string | null
  record: DecisionRecord | null
  items: Item[]
  projects: string[]
  evidenceAt: string | null
}

/** One row for each published decision or citation, with links only to items in this plan. */
export function decisionsOf({ decisions, decisionText, items }: PlanFile): Decision[] {
  const byId = new Map<string, Decision>()
  const byKey = new Map(items.map((item) => [item.key, item]))
  const row = (id: string) => {
    let found = byId.get(id)
    if (!found) {
      found = { id, text: decisionText.get(id) ?? null, record: null, items: [], projects: [], evidenceAt: null }
      byId.set(id, found)
    }
    return found
  }
  const link = (decision: Decision, item: Item) => {
    if (!decision.items.includes(item)) decision.items.push(item)
    if (!decision.projects.includes(item.project)) decision.projects.push(item.project)
  }
  for (const id of decisionText.keys()) if (isDecisionId(id)) row(id)
  const records = new Map(decisions.map((record) => [record.id, record]))
  for (const record of records.values()) {
    const decision = row(record.id)
    decision.record = record
    decision.text = record.text ?? decision.text
    if (record.project) decision.projects.push(record.project)
    for (const key of record.items) {
      const item = byKey.get(key)
      if (item) link(decision, item)
    }
  }
  for (const item of items) {
    for (const { kind, decision: id, at } of item.evidence) {
      if (kind !== "decision" || !id || !isDecisionId(id)) continue
      const decision = row(id)
      link(decision, item)
      const time = instant(at)
      if (Number.isFinite(time) && (decision.evidenceAt === null || time < instant(decision.evidenceAt))) decision.evidenceAt = at
    }
    const answer = item.answer?.decision
    if (answer && isDecisionId(answer)) link(row(answer), item)
  }
  return [...byId.values()].sort((a, b) => b.id.localeCompare(a.id, undefined, { numeric: true }))
}

/** A decision timestamp wins; the first published citation is a fallback with its own label. */
export function decisionTime(row: Decision) {
  if (row.record?.at && day(row.record.at)) return { at: row.record.at, fromEvidence: false }
  return { at: row.evidenceAt, fromEvidence: true }
}

/** Filter by the row's projects, recorded attribute, UTC day and written text. */
export function matchingDecisions(rows: Decision[], { project, by, from, through, search }: DecisionFilters) {
  const query = search?.trim().toLowerCase()
  const start = from && isDay(from) ? from : null
  const end = through && isDay(through) ? through : null
  return rows.filter((row) => {
    if (project && !row.projects.includes(project)) return false
    if (by && (row.record?.attribute ?? "unknown") !== by) return false
    if (start || end) {
      const date = day(decisionTime(row).at)?.slice(0, 10)
      if (!date || (start && date < start) || (end && date > end)) return false
    }
    return !query || `${row.id} ${row.text ?? ""} ${row.record?.actor ?? ""}`.toLowerCase().includes(query)
  })
}
