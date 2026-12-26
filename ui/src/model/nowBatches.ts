export const BATCH_STEPS = ["pick", "admission", "write", "review", "land", "install", "close", "shown"] as const
const STATES = ["done", "running", "waiting", "broken", "missing"] as const

export type BatchStage = typeof BATCH_STEPS[number]
type BatchState = typeof STATES[number]

interface Proof {
  line: string
  link: string | null
}

export interface BatchStep {
  step: BatchStage
  state: BatchState
  at: number | null
  reason: string | null
  link: string | null
  incident: string | null
  proofs: Proof[]
}

interface Batch {
  id: string
  computer: string
  items: string[]
  updatedAt: number
  steps: BatchStep[]
}

export interface BatchesFile {
  batches: Batch[]
  reason: string | null
  omitted: number
}

const object = (input: unknown): Record<string, unknown> => {
  if (!input || typeof input !== "object" || Array.isArray(input)) throw new Error("Expected a batch record")
  return input as Record<string, unknown>
}
const text = (input: unknown) => typeof input === "string" && input.trim() ? input : null

/** Times are UTC seconds in the release files. */
function seconds(input: unknown): number {
  if (typeof input !== "number" || !Number.isInteger(input) || input < 0 || input > 253402300799) throw new Error("Invalid batch time")
  return input
}

/** Only the snapshot, a plan selection or a GitHub evidence page may be opened. */
function link(input: unknown): string | null {
  if (typeof input !== "string") return null
  if (input === "./batches.json" || /^#sel=[\w.-]+:[\w.:-]+$/.test(input)) return input
  return /^https:\/\/github\.com\/[\w.-]+\/[\w.-]+\/(?:pull\/\d+|actions\/runs\/\d+|commit\/[a-f0-9]{40,64})$/.test(input) ? input : null
}

/** Read the exact stage order and keep missing evidence separate from a reported wait. */
function readStep(input: unknown, name: BatchStage): BatchStep {
  const row = object(input)
  const state = STATES.find((value) => value === row.state)
  if (row.step !== name || !state) throw new Error("Invalid batch stage")
  return {
    step: name, state, at: state === "missing" ? null : seconds(row.at),
    reason: text(row.reason), link: state === "missing" ? null : link(row.link),
    incident: link(row.incident),
    proofs: Array.isArray(row.proofs) ? row.proofs.flatMap((input) => {
      const proof = object(input)
      const line = text(proof.line)
      return line ? [{ line, link: link(proof.link) }] : []
    }) : [],
  }
}

/** Decode the projection shared with the nightly reader. It arrives in attention order. */
export function readBatches(input: unknown): BatchesFile {
  const file = object(input)
  if (file.schema !== 1 || !Array.isArray(file.batches)) throw new Error("Invalid batch file")
  const generated = seconds(file.generated_at)
  const omitted = file.omitted === undefined ? 0 : file.omitted
  if (typeof omitted !== "number" || !Number.isSafeInteger(omitted) || omitted < 0) throw new Error("Invalid omitted batch count")
  return {
    reason: text(file.reason),
    omitted,
    batches: file.batches.map((input) => {
      const row = object(input)
      const id = text(row.id)
      const steps = row.steps
      const items: unknown = row.items
      if (!id || typeof row.computer !== "string" || !Array.isArray(items)
        || !Array.isArray(steps) || steps.length !== BATCH_STEPS.length) throw new Error("Invalid batch")
      const decoded = BATCH_STEPS.map((name, index) => readStep(steps[index], name))
      if (decoded.at(-1)?.at !== generated) throw new Error("Batch time does not match the release")
      return {
        id, computer: row.computer, updatedAt: seconds(row.updated_at),
        items: items.map((item: unknown) => {
          if (typeof item !== "string") throw new Error("Invalid batch item")
          return item
        }),
        steps: decoded,
      }
    }),
  }
}
