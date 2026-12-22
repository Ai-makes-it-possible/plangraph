import { isRaw, num, raw, str, strings } from "./check"
import { LIMIT_MS, loadFile } from "./load"

/** The paths of the service that saves under the owner's login (docs/specs/PG-ANSWER-UI.md). */
const API = "/next/api"

export type Delivery = "confirmed" | "unconfirmed"

export interface Answer {
  options: string[]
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
    const answer = { options: strings(a.options), text: typeof a.text === "string" ? a.text : "", login, at, seq }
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

/** A read that shows a lower number than one already held is older than it and is ignored there. */
export function merge(held: OwnerState | null, read: OwnerState): OwnerState {
  if (!held) return read
  const older = read.order.seq < held.order.seq
  const answers = new Map(read.answers)
  for (const [key, answer] of held.answers) {
    if (answer.seq > (answers.get(key)?.seq ?? 0)) answers.set(key, answer)
  }
  return { ...read, answers, order: older ? held.order : read.order, canUndo: older ? held.canUndo : read.canUndo }
}

export interface AnswerRequest {
  request_id: string
  key: string
  options: string[]
  text: string
  replaces: number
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

export type Outcome =
  | { kind: "saved"; login: string; at: string; seq: number; to: string | null; delivery: Delivery }
  | { kind: "refused"; reason: string }
  /** Something else is in effect by now; the state says what. */
  | { kind: "conflict"; reason: string }
  /** It may be saved or not; only the identical request can tell. */
  | { kind: "unknown" }

export interface Sending {
  get?: Get
  /** Called after every attempt whose outcome is not known. */
  onUnknown?: () => void
  pauseMs?: number
}

const REPEATS = 3
const UNKNOWN: Outcome = { kind: "unknown" }

async function once(path: string, body: string, get: Get): Promise<Outcome> {
  let response: Response
  try {
    const headers = { "Content-Type": "application/json" }
    // A redirect could lead to another server, so none is followed.
    response = await get(`${API}/${path}`, { method: "POST", headers, body, cache: "no-store", redirect: "error", signal: AbortSignal.timeout(LIMIT_MS) })
  } catch {
    return UNKNOWN
  }
  const reply = raw(await response.json().catch(() => null))
  if (response.ok && reply.saved === true) {
    const [login, at, seq] = [str(reply.login), str(reply.at), num(reply.seq)]
    return login && at && seq !== null ? { kind: "saved", login, at, seq, to: str(reply.to), delivery: delivery(reply.delivery) } : UNKNOWN
  }
  if (reply.unknown === true) return UNKNOWN
  const reason = str(reply.reason)
  if (response.status === 409) return { kind: "conflict", reason: reason ?? "something else was saved meanwhile" }
  if (reply.saved === false) return { kind: "refused", reason: reason ?? "the service gave no reason" }
  if (response.status >= 400 && response.status < 500) return { kind: "refused", reason: reason ?? "not allowed" }
  return UNKNOWN
}

/** Sends a request and repeats it unchanged, with its `request_id`, while the outcome is not known. */
async function send(path: string, request: object, { get = fetch, onUnknown, pauseMs = 1000 }: Sending): Promise<Outcome> {
  const body = JSON.stringify(request)
  for (let attempt = 0; ; attempt++) {
    const outcome = await once(path, body, get)
    if (outcome.kind !== "unknown") return outcome
    onUnknown?.()
    if (attempt === REPEATS) return outcome
    await new Promise((done) => setTimeout(done, pauseMs))
  }
}

export const saveAnswer = (request: AnswerRequest, sending: Sending = {}) => send("answer", request, sending)
export const saveOrder = (request: OrderRequest, sending: Sending = {}) => send("order", request, sending)
export const undoOrder = (request: UndoRequest, sending: Sending = {}) => send("undo", request, sending)
