/** The writes of the page: what each request holds, what came of it, and when it is sent again. */
import { isRaw, num, raw, str, strings } from "./check"
import { LIMIT_MS } from "./load"
import { API, delivery, flag, LOGIN_HEADER, wayOf, type Delivery, type Get, type Way } from "./owner"
import type { Colours } from "@/shell/theme"

export interface AnswerRequest {
  request_id: string
  key: string
  options: string[]
  text: string
  replaces: number
  /** The digest of the question that was on the page. */
  shown: string
  /** The hash of the lift list that was on the page, if one was. */
  lift_shown?: string
}

export async function digest(parts: string[]): Promise<string> {
  const bytes = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(parts.join("\u001f")))
  return Array.from(new Uint8Array(bytes), (byte) => byte.toString(16).padStart(2, "0")).join("")
}
export interface LaterRequest {
  request_id: string
  key: string
  /** `YYYY-MM-DD`, or empty to take the reminder back. */
  day: string
  replaces: number
}
export interface MoreRequest {
  request_id: string
  key: string
  text: string
  replaces: number
  shown: string
}
export interface OrderRequest {
  request_id: string
  order: string[]
  replaces: number
}
export interface ProfileRequest {
  request_id: string
  name: string
  colours: Colours
  language?: string
  order: string[]
  replaces: number
}
export interface UndoRequest {
  request_id: string
  replaces: number
}

export interface SettingRequest {
  request_id: string
  key: string
  value: number | null
  before: number | null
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
  /** For an answer: whether the item changed after it; null where the reply does not say. */
  itemChanged: boolean | null
  /** The service cannot read what is in effect; `value` is null then. */
  unreadable: boolean
}

export type Outcome =
  | { kind: "saved"; login: string; at: string; seq: number; to: string | null; delivery: Delivery; labels: string[]; way?: Way }
  | { kind: "refused"; reason: string }
  /** Something else is in effect by now; the state says what. */
  | { kind: "conflict"; reason: string; inEffect?: InEffect }
  /** The question is not the one that was shown; nothing is stored. */
  | { kind: "changed"; question: Record<string, unknown> }
  /** It may be saved or not; only the identical request can tell. */
  | { kind: "unknown" }

export interface Sending {
  get?: Get
  /** The login the write is made for; the service authenticates the caller separately. */
  login?: string | null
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
  const known = { itemChanged: flag(reply.item_changed), unreadable: reply.unreadable === true }
  return { value: reply.value, login: str(reply.login), at: str(reply.at), seq, to: str(reply.to), delivery: delivery(reply.delivery), ...known }
}

async function once(path: string, body: string, get: Get, unsure: boolean, { login, onShut }: Sending): Promise<Outcome> {
  let response: Response
  try {
    const headers = { "Content-Type": "application/json", ...(login ? { [LOGIN_HEADER]: login } : {}) }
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
    return login && at && seq !== null ? { kind: "saved", login, at, seq, to: str(reply.to), delivery: delivery(reply.delivery), labels, ...wayOf(reply.sent, seq) } : UNKNOWN
  }
  // After an unknown outcome only the service, which says `saved`, can tell that nothing was saved.
  // A login that is not admitted any more is told nothing about the earlier attempt, and neither is
  // a path that is not passed on any more.
  if (reply.unknown === true || (unsure && (reply.saved !== false || shut || response.status === 404))) return UNKNOWN
  // The login proxy, or a service of before, does not pass this path on.
  if (response.status === 404) return { kind: "refused", reason: "not switched on yet" }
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
async function send(path: string, request: object, sending: Sending): Promise<Outcome> {
  const { get = fetch, onUnknown, signal, pauseMs = 1000, unsure = false } = sending
  const body = JSON.stringify(request)
  for (let attempt = 0; ; attempt++) {
    if (signal?.aborted) return UNKNOWN
    const outcome = await once(path, body, get, unsure || attempt > 0, sending)
    if (outcome.kind !== "unknown") return outcome
    onUnknown?.()
    if (attempt === REPEATS) return outcome
    await pause(pauseMs, signal)
  }
}

export const saveAnswer = (request: AnswerRequest, sending: Sending = {}) => send("answer", request, sending)
export const saveLater = (request: LaterRequest, sending: Sending = {}) => send("later", request, sending)
export const saveMore = (request: MoreRequest, sending: Sending = {}) => send("more", request, sending)
export const saveOrder = (request: OrderRequest, sending: Sending = {}) => send("order", request, sending)
export const undoOrder = (request: UndoRequest, sending: Sending = {}) => send("undo", request, sending)
export const saveProfile = (request: ProfileRequest, sending: Sending = {}) => send("profile", request, sending)
export const saveSetting = (request: SettingRequest, sending: Sending = {}) => send("setting", request, sending)
