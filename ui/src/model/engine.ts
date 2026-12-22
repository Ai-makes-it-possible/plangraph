import ELK from "elkjs/lib/elk-api.js"
import workerUrl from "elkjs/lib/elk-worker.min.js?url"
import type { Engine } from "./layout"

const LIMIT_MS = 10_000

let elk: InstanceType<typeof ELK> | null = null
let fail: (error: Error) => void = () => {}
let failed: Promise<never>

function start() {
  failed = new Promise<never>((_, reject) => {
    fail = reject
  })
  failed.catch(() => {})
  return new ELK({
    workerFactory: () => {
      const worker = new Worker(workerUrl)
      worker.addEventListener("error", (event) => fail(new Error(event.message || "the layout worker did not start")))
      return worker
    },
  })
}

/** The layered layout in a worker. A worker that fails or hangs is replaced by the next call. */
export const workerEngine: Engine = async (graph) => {
  elk ??= start()
  let timer: ReturnType<typeof setTimeout> | undefined
  const late = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new Error("the layout took too long")), LIMIT_MS)
  })
  try {
    return await Promise.race([elk.layout(graph), failed, late])
  } catch (error) {
    elk?.terminateWorker()
    elk = null
    throw error
  } finally {
    clearTimeout(timer)
  }
}

let warmed = false

/** Starts the worker before the first step needs it. A failure shows on that step. */
export function warmUp() {
  if (warmed) return
  warmed = true
  const box = (id: string) => ({ id, width: 1, height: 1 })
  workerEngine({
    id: "warm",
    layoutOptions: { "elk.algorithm": "layered" },
    children: [box("a"), box("b")],
    edges: [{ id: "e", sources: ["a"], targets: ["b"] }],
  }).catch(() => {})
}
