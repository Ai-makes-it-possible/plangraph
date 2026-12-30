import { reportedActivity } from "./agentSummary"
import type { HostCard, Run } from "./now"

export interface TreeNode {
  name: string
  host: string | null
  kind: string | null
  wait: string | null
  /** Named as a parent, but no computer lists it. */
  ended: boolean
  /** Named as a parent by a name that several agents have: which one is meant is not known. */
  unsure: boolean
  /** Last known before its computer stopped answering. */
  old: boolean
  children: TreeNode[]
}

const byName = (a: TreeNode, b: TreeNode) => a.name.localeCompare(b.name)

/** One tree per agent that started others, across computers; an agent alone is in none. */
export function trees(cards: HostCard[]): TreeNode[] {
  const listed: { node: TreeNode; run: Run }[] = []
  for (const card of cards) {
    for (const run of card.runs) {
      if (run.name === null) continue
      const wait = reportedActivity(run) === "waiting" ? run.wait : null
      const node: TreeNode = { name: run.name, host: card.host, kind: run.kind, wait, ended: false, unsure: false, old: run.old, children: [] }
      listed.push({ node, run })
    }
  }
  const unlisted = new Map<string, TreeNode>()
  const stand = (key: unknown[], name: string, unsure: boolean) => {
    const at = JSON.stringify(key)
    const node = unlisted.get(at) ?? { name, host: null, kind: null, wait: null, ended: !unsure, unsure, old: false, children: [] }
    unlisted.set(at, node)
    return node
  }
  const above = new Map<TreeNode, TreeNode>()
  for (const { node, run } of listed) {
    const { parent, parentId } = run
    if (parent === null) continue
    let found: TreeNode | undefined
    if (parentId !== null) {
      // The collector saw the parent's process or session, so it is on the same computer.
      found = listed.find((other) => other.node.host === node.host && other.run.id === parentId)?.node
      found ??= stand([node.host, parentId], parent, false)
    } else {
      // A record names its parent only by a name, which may repeat on any computer.
      const named = listed.filter((other) => other.node.name === parent)
      const others = named.filter((other) => other.node !== node)
      if (named.length && !others.length) continue
      const unsure = others.length > 1
      found = others.length === 1 ? others[0]!.node : stand([parent, unsure], parent, unsure)
    }
    // Agents that name each other must not close a ring.
    let up: TreeNode | undefined = found
    while (up && up !== node) up = above.get(up)
    if (up) continue
    above.set(node, found)
    found.children.push(node)
    found.children.sort(byName)
  }
  return [...listed.map((entry) => entry.node), ...unlisted.values()].filter((node) => !above.has(node) && node.children.length > 0).sort(byName)
}
