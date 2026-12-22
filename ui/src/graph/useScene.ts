import { useEffect, useState } from "react"
import { workerEngine } from "@/model/engine"
import { layoutGraph } from "@/model/layout"
import { composeScene, type Scene } from "@/model/scene"
import type { Tree } from "@/model/tree"

export interface Shown {
  tree: Tree
  key: string
  open: Set<string>
  scene?: Scene
  error?: string
}

/** Laid out scenes are kept, so going back is instant. */
const kept = new WeakMap<Tree, Map<string, Scene>>()

/** The scene for the open groups; the last one stays on screen while the next is laid out. */
export function useScene(tree: Tree, openGroups: string[], view: { width: number; height: number } | undefined, beside: number): Shown | null {
  const [shown, setShown] = useState<Shown | null>(null)
  const open = [...openGroups].sort()
  const key = view ? JSON.stringify([tree.project, open, view.width, view.height, beside]) : null

  useEffect(() => {
    if (!view || !key) return
    let live = true
    let known = kept.get(tree)
    if (!known) kept.set(tree, (known = new Map()))
    const set = new Set(open)
    const hit = known.get(key)
    if (hit) {
      setShown({ tree, key, open: set, scene: hit })
      return
    }
    composeScene(tree, set, view, (input) => layoutGraph(workerEngine, input), beside).then(
      (scene) => {
        known.set(key, scene)
        if (live) setShown({ tree, key, open: set, scene })
      },
      (error: unknown) => {
        if (live) setShown({ tree, key, open: set, error: error instanceof Error ? error.message : String(error) })
      },
    )
    return () => {
      live = false
    }
  }, [tree, key])

  return shown?.tree === tree ? shown : null
}
