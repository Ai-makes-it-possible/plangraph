import { useEffect, useRef, useState } from "react"
import type { Layout, LayoutInput } from "@/model/layout"
import type { Job } from "@/model/queue"
import { Recent } from "@/model/recent"
import { composeScene, type Scene } from "@/model/scene"
import type { Tree } from "@/model/tree"

export interface Shown {
  tree: Tree
  key: string
  open: Set<string>
  unfolded: Set<string>
  scene?: Scene
  error?: string
}

/** Laid out pictures are kept, so going back is instant. */
const scenes = new Recent<Scene>()
const groupLayouts = new Recent<Layout>()

const ids = new WeakMap<Tree, number>()
let trees = 0
const idOf = (tree: Tree) => ids.get(tree) ?? (ids.set(tree, ++trees), trees)

/** The scene for the open groups; the last one stays on screen, as pending, while the next is laid out. */
export function useScene(
  tree: Tree,
  openGroups: string[],
  unfoldedGroups: string[],
  view: { width: number; height: number } | undefined,
  beside: number,
): (Shown & { pending: boolean }) | null {
  const [shown, setShown] = useState<Shown | null>(null)
  const open = [...openGroups].sort()
  const key = JSON.stringify([idOf(tree), tree.project, open, [...unfoldedGroups].sort()])
  // Read when the open groups change: a window that changes its size keeps the picture.
  const space = useRef({ view, beside })
  space.current = { view, beside }
  const ready = view !== undefined

  useEffect(() => {
    const { view, beside } = space.current
    if (!view) return
    const kept = JSON.stringify([key, view.width, view.height, beside])
    // In the order the groups were opened.
    const set = new Set(openGroups)
    const unfolded = new Set(unfoldedGroups)
    const hit = scenes.get(kept)
    if (hit) {
      setShown({ tree, key, open: set, unfolded, scene: hit })
      return
    }
    let live = true
    let job: Job<Layout> | undefined
    // A group that is already laid out is not laid out again when another one opens.
    // The engine is loaded with the first picture that is asked for.
    const layout = async (input: LayoutInput) => {
      const { layoutPicture } = await import("@/model/engine")
      // A picture that is no longer asked for must not take the place of a newer one in the line.
      if (!live) throw new Error("a newer picture was asked for")
      job = layoutPicture("scene", JSON.stringify([input.nodes, input.edges, input.aspect, input.maxWidth]), groupLayouts, input)
      return job.done
    }
    composeScene(tree, set, view, layout, beside, () => !live, unfolded).then(
      (scene) => {
        scenes.set(kept, scene)
        if (live) setShown({ tree, key, open: set, unfolded, scene })
      },
      (error: unknown) => {
        if (live) setShown({ tree, key, open: set, unfolded, error: error instanceof Error ? error.message : String(error) })
      },
    )
    return () => {
      live = false
      job?.drop()
    }
  }, [tree, key, ready])

  if (shown?.tree !== tree) return null
  if (shown.key !== key) return { ...shown, pending: true }
  // The order of the groups is the address's, also where it changed while they were laid out.
  return { ...shown, open: new Set(openGroups), pending: false }
}
