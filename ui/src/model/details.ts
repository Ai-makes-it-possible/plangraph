import type { Evidence, Item } from "@/data/plan"
import { waitsForOwner } from "./counts"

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

/** What keeps an unfinished item from being done: other items, and the owner. */
export function waitsFor(item: Item, index: ItemIndex): { on: Dependency[]; owner: boolean } {
  if (item.state === "done" || item.state === "cancelled") return { on: [], owner: false }
  return { on: dependenciesOf(item, index).filter((d) => d.item?.state !== "done"), owner: waitsForOwner(item) }
}

export interface EvidenceRow {
  kind: string
  at: string | null
  verified: boolean
  parts: { text: string; href?: string }[]
}

const REPOSITORY = /^[A-Za-z0-9][\w.-]*\/[A-Za-z0-9][\w.-]*$/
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
