import ELK from "elkjs/lib/elk-api.js"
import workerUrl from "elkjs/lib/elk-worker.min.js?url"
import { layoutGraph, type Engine, type Layout, type LayoutInput } from "./layout"
import { singleWorker, type Layouter } from "./worker"
import { jobQueue, type Job } from "./queue"
import type { Recent } from "./recent"

/** Layout work of the page: one job at a time on one worker. */
export const layoutJob = jobQueue()

function start(fail: (error: Error) => void): Layouter {
  return new ELK({
    workerFactory: () => {
      const worker = new Worker(workerUrl)
      worker.addEventListener("error", (event) => fail(new Error(event.message || "the layout worker did not start")))
      return worker
    },
  })
}

/** The layered layout in a worker. A worker that fails or hangs is replaced by the next call. */
export const workerEngine: Engine = singleWorker(start)

/**
 * A layout from `kept`, or a new one: at once where no box depends on another, as that needs no
 * worker, else in its turn at the worker.
 */
export function layoutPicture(kind: string, key: string, kept: Pick<Recent<Layout>, "get" | "set">, input: LayoutInput): Job<Layout> {
  const make = async () => {
    const hit = kept.get(key)
    if (hit) return hit
    const layout = await layoutGraph(workerEngine, input)
    kept.set(key, layout)
    return layout
  }
  return kept.get(key) || !input.edges.length ? { done: make(), drop: () => {} } : layoutJob(kind, make)
}

let warmed = false

/** Starts the worker before the first step needs it. A failure shows on that step. */
export function warmUp() {
  if (warmed) return
  warmed = true
  const box = (id: string) => ({ id, width: 1, height: 1 })
  layoutJob("warm", () =>
    workerEngine({
      id: "warm",
      layoutOptions: { "elk.algorithm": "layered" },
      children: [box("a"), box("b")],
      edges: [{ id: "e", sources: ["a"], targets: ["b"] }],
    }),
  ).done.catch(() => {})
}
