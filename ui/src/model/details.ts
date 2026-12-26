import { REPOSITORY, type Evidence, type Item } from "@/data/plan"
import { STATE } from "@/graph/states"
import { isClosed, isRule, waitsOnOwner } from "./counts"
import { decisionParts } from "./decisionParts"
import { namedRefs } from "./refs"

export interface ItemIndex {
  byKey: Map<string, Item>
  /** Items that depend on a key, over all projects. */
  dependents: Map<string, Item[]>
}

export interface Dependency {
  key: string
  /** Undefined when the plan does not hold it. */
  item: Item | undefined
}

export function indexItems(items: Item[]): ItemIndex {
  const byKey = new Map(items.map((i) => [i.key, i]))
  const dependents = new Map<string, Item[]>()
  for (const item of items) {
    for (const key of new Set(item.dependsOn)) {
      if (key === item.key) continue
      let list = dependents.get(key)
      if (!list) dependents.set(key, (list = []))
      list.push(item)
    }
  }
  return { byKey, dependents }
}

export function dependenciesOf(item: Item, index: ItemIndex): Dependency[] {
  return [...new Set(item.dependsOn)].filter((key) => key !== item.key).map((key) => ({ key, item: index.byKey.get(key) }))
}

/** What keeps an unfinished item from being done: other items that are not closed, and the owner. */
export function waitsFor(item: Item, index: ItemIndex): { on: Dependency[]; owner: boolean } {
  if (isClosed(item)) return { on: [], owner: false }
  return { on: dependenciesOf(item, index).filter((d) => !d.item || !(isClosed(d.item) || isRule(d.item))), owner: waitsOnOwner(item) }
}

export interface EvidenceRow {
  kind: string
  at: string | null
  verified: boolean
  parts: { text: string; href?: string }[]
}

const COMMIT = /^[0-9a-f]{7,40}$/i
const short = (revision: string) => (COMMIT.test(revision) ? revision.slice(0, 7) : revision)

/** A link only where the evidence itself names the repository, and the value is what it claims to be. */
export function evidenceRows(evidence: Evidence[]): EvidenceRow[] {
  return evidence.map(({ kind, at, verified, commit, repo, prs, decision, host, hosts, landings }) => {
    const named = repo !== null && REPOSITORY.test(repo) ? repo : null
    const link = (path: string) => (named ? { href: `https://github.com/${named}/${path}` } : {})
    const parts: EvidenceRow["parts"] = prs.map((pr) => ({ text: `pull request #${pr}`, ...link(`pull/${pr}`) }))
    if (commit && COMMIT.test(commit)) parts.push({ text: `commit ${short(commit)}`, ...link(`commit/${commit}`) })
    for (const revision of landings) parts.push({ text: `landed ${short(revision)}`, ...(COMMIT.test(revision) ? link(`commit/${revision}`) : {}) })
    if (decision) parts.push({ text: `decision ${decision}` })
    if (host) parts.push({ text: `on ${host}` })
    for (const each of hosts) parts.push({ text: each.revision === null ? `on ${each.host}` : `on ${each.host} at ${short(each.revision)}` })
    return { kind, at, verified, parts }
  })
}

const BRIEF_LIMIT = 4_000
const TRUNCATED = "\n\n[Brief truncated]"

/** A portable brief made from published text and references, with a marker inside the cap. */
export function agentBrief(item: Item, index: ItemIndex): string {
  const parts = decisionParts(item.description)
  const dependencies = dependenciesOf(item, index).map(({ key, item }) =>
    `- ${key} (${item ? STATE[item.state].label : "state not known"})`,
  )
  const links = [...new Set([
    ...(item.choices?.refs ?? parts.refs),
    ...namedRefs(parts.body, item.project, (key) => index.byKey.has(key)).map((ref) => ref.text),
    ...item.knowledgeRefs,
    ...(item.designRef ? [item.designRef] : []),
    ...evidenceRows(item.evidence).flatMap((row) => row.parts.flatMap((part) => part.href ?? [])),
  ])]
  const brief = [
    `${item.key} — ${item.title || item.id}`,
    parts.body,
    item.doneCriteria && `Done when: ${item.doneCriteria}`,
    dependencies.length && `Dependencies\n${dependencies.join("\n")}`,
    links.length && `Links\n${links.map((link) => `- ${link}`).join("\n")}`,
  ].filter(Boolean).join("\n\n")
  if (brief.length <= BRIEF_LIMIT) return brief
  const head = brief.slice(0, BRIEF_LIMIT - TRUNCATED.length).replace(/[\uD800-\uDBFF]$/, "").trimEnd()
  return head + TRUNCATED
}
