import type { TreeNode } from "@/model/nowTree"

/** Who started whom: one list per agent that started others. */
export function NowTrees({ trees }: { trees: TreeNode[] }) {
  if (!trees.length) return null
  return (
    <section className="flex flex-col gap-2">
      <h2 className="text-sm font-bold">Who started whom</h2>
      <div className="grid grid-cols-[repeat(auto-fill,minmax(min(21rem,100%),1fr))] items-start gap-3">
        {trees.map((tree, at) => (
          <ul key={`${tree.host}/${tree.name}/${at}`} data-testid="tree" className="min-w-0 rounded-xl border bg-card px-3 py-2">
            <Branch node={tree} />
          </ul>
        ))}
      </div>
    </section>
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
