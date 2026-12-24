import type { HostCard } from "./now"

export interface TreeNode {
  name: string
  host: string | null
  kind: string | null
  wait: string | null
  /** Named as a parent, but no computer lists it. */
  ended: boolean
  children: TreeNode[]
}

const byName = (a: TreeNode, b: TreeNode) => a.name.localeCompare(b.name)

/** One tree per agent that started others, across computers; an agent alone is in none. */
export function trees(cards: HostCard[]): TreeNode[] {
  const listed: { node: TreeNode; parent: string | null }[] = []
  for (const card of cards) {
    for (const run of card.runs) {
      if (run.name === null) continue
      const node: TreeNode = { name: run.name, host: card.host, kind: run.kind, wait: run.wait, ended: false, children: [] }
      listed.push({ node, parent: run.parent })
    }
  }
  const ended = new Map<string, TreeNode>()
  const above = new Map<TreeNode, TreeNode>()
  for (const { node, parent } of listed) {
    if (parent === null) continue
    const named = listed.filter((other) => other.node.name === parent)
    // A name may repeat between computers: the one on the same computer comes first.
    let found = (named.find((other) => other.node.host === node.host) ?? named[0])?.node
    if (!found) {
      found = ended.get(parent) ?? { name: parent, host: null, kind: null, wait: null, ended: true, children: [] }
      ended.set(parent, found)
    }
    // Agents that name each other must not close a ring.
    let up: TreeNode | undefined = found
    while (up && up !== node) up = above.get(up)
    if (up) continue
    above.set(node, found)
    found.children.push(node)
    found.children.sort(byName)
  }
  return [...listed.map((entry) => entry.node), ...ended.values()].filter((node) => !above.has(node) && node.children.length > 0).sort(byName)
}
