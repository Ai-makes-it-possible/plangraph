import { isRaw, num, raw, str, strings } from "./check"
import { LIMIT_MS, loadFile } from "./load"

/** The paths of the service that saves under the owner's login (docs/specs/PG-ANSWER-UI.md). */
const API = "/next/api"

export type Delivery = "confirmed" | "unconfirmed"

export interface Answer {
  options: string[]
  /** The words of the chosen options as the service stored them; none for an older answer or service. */
  labels: string[]
  text: string
  login: string
  at: string
  seq: number
  /** The session the answer was sent to. */
  to: string | null
  delivery: Delivery
  /** The item changed after this answer was given. */
  itemChanged: boolean
}

/** What he answered, in the words stored with it; without them a choice is named by its id. */
export const hisWords = ({ options, labels, text }: Pick<Answer, "options" | "labels" | "text">) =>
  [options.map((id, i) => labels[i] || id).join(", "), text].filter(Boolean).join("; ")

export interface Order {
  order: string[]
  /** Null while no order is saved; `seq` is 0 then. */
  login: string | null
  at: string | null
  seq: number
}

export interface OwnerState {
  canWrite: boolean
  login: string | null
  /** The answer in effect, by item key. */
  answers: Map<string, Answer>
  order: Order
  canUndo: boolean
}

export type Unread = "missing" | "broken" | "refused"
export type StateRead = { ok: true; data: OwnerState } | { ok: false; reason: Unread }

type Get = (url: string, init?: RequestInit) => Promise<Response>

const delivery = (value: unknown): Delivery => (value === "confirmed" ? "confirmed" : "unconfirmed")

export function readState(value: unknown): OwnerState {
  const file = raw(value)
  const order = raw(file.order)
  const seq = num(order.seq)
  if (typeof file.can_write !== "boolean" || !isRaw(file.answers) || !Array.isArray(order.order) || seq === null) {
    throw new Error("not the state")
  }
  const answers = Object.entries(file.answers).flatMap(([key, entry]): [string, Answer][] => {
    const a = raw(entry)
    const [login, at, seq] = [str(a.login), str(a.at), num(a.seq)]
    if (!login || !at || seq === null) return []
    const answer = { options: strings(a.options), labels: strings(a.labels), text: typeof a.text === "string" ? a.text : "", login, at, seq }
    return [[key, { ...answer, to: str(a.to), delivery: delivery(a.delivery), itemChanged: a.item_changed === true }]]
  })
  return {
    canWrite: file.can_write,
    login: str(file.login),
    answers: new Map(answers),
    order: { order: strings(order.order), login: str(order.login), at: str(order.at), seq },
    canUndo: file.can_undo === true,
  }
}

export async function loadOwnerState(get: Get = fetch): Promise<StateRead> {
  let refused = false
  const result = await loadFile(`${API}/state`, readState, async (url, init) => {
    const response = await get(url, init)
    refused = response.status === 401 || response.status === 403
    return response
  })
  return !result.ok && refused ? { ok: false, reason: "refused" } : result
}

/** A read that shows a lower number than one already held is older than it and is ignored there; both are of one viewer. */
export function merge(held: OwnerState | null, read: OwnerState): OwnerState {
  if (!held) return read
  const older = read.order.seq < held.order.seq
  const answers = new Map(read.answers)
  for (const [key, answer] of held.answers) {
    if (answer.seq > (answers.get(key)?.seq ?? 0)) answers.set(key, answer)
  }
  return { ...read, answers, order: older ? held.order : read.order, canUndo: older ? held.canUndo : read.canUndo }
}

/** The service has refused a save because the question changed: what is held was not given to the new one. */
export function noteChanged(state: OwnerState, key: string): OwnerState {
  const held = state.answers.get(key)
  return held ? { ...state, answers: new Map(state.answers).set(key, { ...held, itemChanged: true }) } : state
}

/** A confirmed save replaces what is held only when its number is higher. */
export const noteOrder = (state: OwnerState, order: Order): OwnerState => (order.seq > state.order.seq ? { ...state, order } : state)
export const noteAnswer = (state: OwnerState, key: string, answer: Answer): OwnerState =>
  answer.seq > (state.answers.get(key)?.seq ?? 0) ? { ...state, answers: new Map(state.answers).set(key, answer) } : state

export interface AnswerRequest {
  request_id: string
  key: string
  options: string[]
  text: string
  replaces: number
  /** The digest of the question that was on the page. */
  shown: string
}

export async function digest(parts: string[]): Promise<string> {
  const bytes = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(parts.join("\u001f")))
  return Array.from(new Uint8Array(bytes), (byte) => byte.toString(16).padStart(2, "0")).join("")
}
export interface OrderRequest {
  request_id: string
  order: string[]
  replaces: number
}
export interface UndoRequest {
  request_id: string
  replaces: number
}

/** What a 409 says is saved now, with `seq` 0 and no value when nothing is. */
export interface InEffect {
  /** `options` and `text` for an answer, the list of the projects for an order. */
  value: unknown
  login: string | null
  at: string | null
  seq: number
  to: string | null
  delivery: Delivery
  /** For an answer: the item changed after it. False where the reply does not say. */
  itemChanged: boolean
}

export type Outcome =
  | { kind: "saved"; login: string; at: string; seq: number; to: string | null; delivery: Delivery; labels: string[] }
  | { kind: "refused"; reason: string }
  /** Something else is in effect by now; the state says what. */
  | { kind: "conflict"; reason: string; inEffect?: InEffect }
  /** The question is not the one that was shown; nothing is stored. */
  | { kind: "changed"; question: Record<string, unknown> }
  /** It may be saved or not; only the identical request can tell. */
  | { kind: "unknown" }

export interface Sending {
  get?: Get
  /** Called after every attempt whose outcome is not known. */
  onUnknown?: () => void
  pauseMs?: number
  /** The request was sent before and its outcome is not known. */
  unsure?: boolean
  /** Once aborted, the request is not sent again. */
  signal?: AbortSignal
  /** Called for a reply of 401 or 403. */
  onShut?: () => void
}

const REPEATS = 3
const UNKNOWN: Outcome = { kind: "unknown" }

function inEffect(reply: Record<string, unknown>): InEffect | undefined {
  const seq = num(reply.seq)
  if (seq === null) return undefined
  const itemChanged = reply.item_changed === true
  return { value: reply.value, login: str(reply.login), at: str(reply.at), seq, to: str(reply.to), delivery: delivery(reply.delivery), itemChanged }
}

async function once(path: string, body: string, get: Get, unsure: boolean, onShut?: () => void): Promise<Outcome> {
  let response: Response
  try {
    const headers = { "Content-Type": "application/json" }
    // A redirect could lead to another server, so none is followed.
    response = await get(`${API}/${path}`, { method: "POST", headers, body, cache: "no-store", redirect: "error", signal: AbortSignal.timeout(LIMIT_MS) })
  } catch {
    return UNKNOWN
  }
  const shut = response.status === 401 || response.status === 403
  if (shut) onShut?.()
  const reply = raw(await response.json().catch(() => null))
  if (response.ok && reply.saved === true) {
    const [login, at, seq] = [str(reply.login), str(reply.at), num(reply.seq)]
    const labels = strings(raw(reply.value).labels)
    return login && at && seq !== null ? { kind: "saved", login, at, seq, to: str(reply.to), delivery: delivery(reply.delivery), labels } : UNKNOWN
  }
  // After an unknown outcome only the service, which says `saved`, can tell that nothing was saved.
  // A login that is not admitted any more is told nothing about the earlier attempt.
  if (reply.unknown === true || (unsure && (reply.saved !== false || shut))) return UNKNOWN
  const reason = str(reply.reason)
  if (response.status === 409 && reply.changed === true && isRaw(reply.question)) return { kind: "changed", question: reply.question }
  if (response.status === 409) return { kind: "conflict", reason: reason ?? "something else was saved meanwhile", inEffect: inEffect(reply) }
  if (reply.saved === false) return { kind: "refused", reason: reason ?? "the service gave no reason" }
  if (response.status >= 400 && response.status < 500) return { kind: "refused", reason: reason ?? "not allowed" }
  return UNKNOWN
}

/** Resolves after `ms`, or at once when the signal is aborted; no timer stays behind. */
const pause = (ms: number, signal?: AbortSignal) =>
  new Promise<void>((done) => {
    if (signal?.aborted) return done()
    const end = () => {
      clearTimeout(timer)
      signal?.removeEventListener("abort", end)
      done()
    }
    const timer = setTimeout(end, ms)
    signal?.addEventListener("abort", end)
  })

/** Sends a request and repeats it unchanged, with its `request_id`, while the outcome is not known. */
async function send(path: string, request: object, { get = fetch, onUnknown, onShut, signal, pauseMs = 1000, unsure = false }: Sending): Promise<Outcome> {
  const body = JSON.stringify(request)
  for (let attempt = 0; ; attempt++) {
    if (signal?.aborted) return UNKNOWN
    const outcome = await once(path, body, get, unsure || attempt > 0, onShut)
    if (outcome.kind !== "unknown") return outcome
    onUnknown?.()
    if (attempt === REPEATS) return outcome
    await pause(pauseMs, signal)
  }
}

export const saveAnswer = (request: AnswerRequest, sending: Sending = {}) => send("answer", request, sending)
export const saveOrder = (request: OrderRequest, sending: Sending = {}) => send("order", request, sending)
export const undoOrder = (request: UndoRequest, sending: Sending = {}) => send("undo", request, sending)
