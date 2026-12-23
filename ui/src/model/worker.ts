import type { ElkNode } from "elkjs/lib/elk-api.js"
import type { Engine } from "./layout"

export const LIMIT_MS = 10_000

export interface Layouter {
  layout(graph: ElkNode): Promise<ElkNode>
  terminateWorker(): void
}

/**
 * Calls go to the worker one after another, so that the time limit counts only the work itself
 * and a late failure cannot stop a worker that serves a later call.
 */
export function singleWorker(start: (fail: (error: Error) => void) => Layouter, limit = LIMIT_MS): Engine {
  let current: { layouter: Layouter; failed: Promise<never> } | null = null
  let last: Promise<unknown> = Promise.resolve()
  const run = async (graph: ElkNode) => {
    if (!current) {
      let fail!: (error: Error) => void
      const failed = new Promise<never>((_, reject) => {
        fail = reject
      })
      failed.catch(() => {})
      current = { layouter: start(fail), failed }
    }
    const used = current
    let timer: ReturnType<typeof setTimeout> | undefined
    const late = new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(new Error("the layout took too long")), limit)
    })
    try {
      return await Promise.race([used.layouter.layout(graph), used.failed, late])
    } catch (error) {
      used.layouter.terminateWorker()
      current = null
      throw error
    } finally {
      clearTimeout(timer)
    }
  }
  return (graph) => {
    const result = last.then(
      () => run(graph),
      () => run(graph),
    )
    last = result
    return result
  }
}
