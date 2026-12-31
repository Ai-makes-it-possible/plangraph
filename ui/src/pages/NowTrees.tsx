import type { TreeNode } from "@/model/nowTree"

/** Who started whom: one list per agent that started others. */
export function NowTrees({ trees }: { trees: TreeNode[] }) {
  if (!trees.length) return null
  const warnings = (node: TreeNode): number => Number(node.unsure || node.old || node.ended) + node.children.reduce((sum, child) => sum + warnings(child), 0)
  const count = trees.reduce((sum, node) => sum + warnings(node), 0)
  return (
    <details className="rounded-xl border bg-card">
      <summary className="disclosure min-h-10 cursor-pointer px-3 py-2 text-sm font-medium focus-visible:outline-2 focus-visible:outline-ring">
        Who started whom ({trees.length}){count > 0 && <span className="ml-2 text-xs text-warn">{count} {count === 1 ? "warning" : "warnings"}</span>}
      </summary>
      <div className="grid grid-cols-[repeat(auto-fill,minmax(min(21rem,100%),1fr))] items-start gap-3 border-t p-2">
        {trees.map((tree, at) => (
          <ul key={`${tree.host}/${tree.name}/${at}`} data-testid="tree" className="min-w-0 rounded-xl border bg-card px-3 py-2">
            <Branch node={tree} />
          </ul>
        ))}
      </div>
    </details>
  )
}

const about = (node: TreeNode) => (node.unsure ? "more than one agent has this name" : node.ended ? "no longer running" : `${node.kind} on ${node.host}`)

function Branch({ node }: { node: TreeNode }) {
  return (
    <li className="min-w-0">
      <p data-testid="node" className="flex flex-wrap items-baseline gap-x-2 py-0.5 text-xs">
        <span className="min-w-0 font-mono text-sm [overflow-wrap:anywhere]">{node.name}</span>
        <span className="text-muted-foreground">{about(node)}</span>
        {node.wait && (
          <span className="font-medium">
            {node.old ? "Was waiting for" : "Waits for"} {node.wait}
          </span>
        )}
        {node.old && (
          <span data-testid="node-old" className="text-warn">
            Old: last known before the computer stopped answering
          </span>
        )}
      </p>
      {node.children.length > 0 && (
        <ul className="ml-1 border-l pl-3">
          {node.children.map((child, at) => (
            <Branch key={`${child.host}/${child.name}/${at}`} node={child} />
          ))}
        </ul>
      )}
    </li>
  )
}
