import type { Evidence, Item } from "@/data/plan"
import type { PullsFile } from "@/data/pulls"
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

/** Links only when both the repository and the value are what they claim to be. */
export function evidenceRows(evidence: Evidence[], repository: string | null): EvidenceRow[] {
  return evidence.map(({ kind, at, verified, commit, repo, prs, decision, host }) => {
    const named = [repo, repository].find((r) => r !== null && REPOSITORY.test(r))
    const link = (path: string) => (named ? { href: `https://github.com/${named}/${path}` } : {})
    const parts: EvidenceRow["parts"] = prs.map((pr) => ({ text: `pull request #${pr}`, ...link(`pull/${pr}`) }))
    if (commit && COMMIT.test(commit)) parts.push({ text: `commit ${commit.slice(0, 7)}`, ...link(`commit/${commit}`) })
    if (decision) parts.push({ text: `decision ${decision}` })
    if (host) parts.push({ text: `on ${host}` })
    return { kind, at, verified, parts }
  })
}

/** The repository of the pull request list, for the projects whose items it names. */
export function repositoryOf(project: string, pulls: PullsFile | null): string | null {
  const named = pulls?.pullRequests.some((p) => p.items.some((key) => key.startsWith(`${project}:`)))
  return named ? pulls!.repository : null
}
