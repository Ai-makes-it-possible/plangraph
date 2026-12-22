import { useEffect, useRef, useState } from "react"
import { layoutJob, workerEngine } from "@/model/engine"
import { layoutGraph, type Layout, type LayoutInput } from "@/model/layout"
import { Recent } from "@/model/recent"
import { composeScene, type Scene } from "@/model/scene"
import type { Tree } from "@/model/tree"

export interface Shown {
  tree: Tree
  key: string
  open: Set<string>
  scene?: Scene
  error?: string
}

/** Laid out pictures are kept, so going back is instant. */
const scenes = new Recent<Scene>()
const groupLayouts = new Recent<Layout>()

const ids = new WeakMap<Tree, number>()
let trees = 0
const idOf = (tree: Tree) => ids.get(tree) ?? (ids.set(tree, ++trees), trees)

/** A group that is already laid out is not laid out again when another one opens. */
async function groupLayout(input: LayoutInput): Promise<Layout> {
  const key = JSON.stringify([input.nodes, input.edges, input.aspect, input.maxWidth])
  const hit = groupLayouts.get(key)
  if (hit) return hit
  const layout = await layoutGraph(workerEngine, input)
  groupLayouts.set(key, layout)
  return layout
}

/** The scene for the open groups; the last one stays on screen, as pending, while the next is laid out. */
export function useScene(
  tree: Tree,
  openGroups: string[],
  view: { width: number; height: number } | undefined,
  beside: number,
): (Shown & { pending: boolean }) | null {
  const [shown, setShown] = useState<Shown | null>(null)
  const open = [...openGroups].sort()
  const key = JSON.stringify([idOf(tree), tree.project, open])
  // Read when the open groups change: a window that changes its size keeps the picture.
  const space = useRef({ view, beside })
  space.current = { view, beside }
  const ready = view !== undefined

  useEffect(() => {
    const { view, beside } = space.current
    if (!view) return
    const kept = JSON.stringify([key, view.width, view.height, beside])
    const set = new Set(open)
    const hit = scenes.get(kept)
    if (hit) {
      setShown({ tree, key, open: set, scene: hit })
      return
    }
    let live = true
    const job = layoutJob("scene", () => composeScene(tree, set, view, groupLayout, beside))
    job.done.then(
      (scene) => {
        scenes.set(kept, scene)
        if (live) setShown({ tree, key, open: set, scene })
      },
      (error: unknown) => {
        if (live) setShown({ tree, key, open: set, error: error instanceof Error ? error.message : String(error) })
      },
    )
    return () => {
      live = false
      job.drop()
    }
  }, [tree, key, ready])

  return shown?.tree === tree ? { ...shown, pending: shown.key !== key } : null
}
