export interface Job<T> {
  done: Promise<T>
  /** Takes the job out while it still waits. A job that is dropped never settles. */
  drop: () => void
}

/** One job runs at a time; of the waiting ones of a kind only the newest is kept. */
export function jobQueue() {
  const waiting = new Map<string, () => Promise<void>>()
  let running = false
  const next = async () => {
    if (running) return
    running = true
    for (let first; (first = waiting.entries().next().value); ) {
      waiting.delete(first[0])
      await first[1]()
    }
    running = false
  }
  return function submit<T>(kind: string, task: () => Promise<T>): Job<T> {
    let start!: () => Promise<void>
    const done = new Promise<T>((resolve, reject) => {
      start = () => task().then(resolve, reject)
    })
    // The newest one goes to the end of the line.
    waiting.delete(kind)
    waiting.set(kind, start)
    queueMicrotask(next)
    return {
      done,
      drop: () => {
        if (waiting.get(kind) === start) waiting.delete(kind)
      },
    }
  }
}
