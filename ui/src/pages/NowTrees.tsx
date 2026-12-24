import type { TreeNode } from "@/model/nowTree"

/** Who started whom: one list per agent that started others. */
export function NowTrees({ trees }: { trees: TreeNode[] }) {
  if (!trees.length) return null
  return (
    <section className="flex flex-col gap-2">
      <h2 className="text-sm font-bold">Who started whom</h2>
      <div className="grid grid-cols-[repeat(auto-fill,minmax(min(21rem,100%),1fr))] items-start gap-3">
        {trees.map((tree) => (
          <ul key={`${tree.host}/${tree.name}`} data-testid="tree" className="min-w-0 rounded-xl border bg-card px-3 py-2">
            <Branch node={tree} />
          </ul>
        ))}
      </div>
    </section>
  )
}

function Branch({ node }: { node: TreeNode }) {
  return (
    <li className="min-w-0">
      <p data-testid="node" className="flex flex-wrap items-baseline gap-x-2 py-0.5 text-xs">
        <span className="min-w-0 font-mono text-sm [overflow-wrap:anywhere]">{node.name}</span>
        <span className="text-muted-foreground">{node.ended ? "no longer running" : `${node.kind} on ${node.host}`}</span>
        {node.wait && <span className="font-medium">Waits for {node.wait}</span>}
      </p>
      {node.children.length > 0 && (
        <ul className="ml-1 border-l pl-3">
          {node.children.map((child) => (
            <Branch key={`${child.host}/${child.name}`} node={child} />
          ))}
        </ul>
      )}
    </li>
  )
}
