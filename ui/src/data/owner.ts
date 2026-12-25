import { isRaw, list, num, raw, str, strings } from "./check"
import { LIMIT_MS, loadFile, type Loaded } from "./load"
import type { Colours } from "@/shell/theme"

/** The paths of the service that saves under the owner's login (docs/specs/PG-ANSWER-UI.md). */
const API = "/next/api"
const LOGIN_HEADER = "Plangraph-Login"

export type Delivery = "confirmed" | "unconfirmed"

export interface Answer {
  /** When it was taken; null before, or where the service could not look it up. Absent from the reply to a save and from a service of before. */
  takenAt?: string | null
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
  /** Whether the item changed after it; null where the service has not said. */
  itemChanged: boolean | null
}

/** What the owner answered, in the words stored with it; without them a choice is named by its id. */
export const chosenWords = ({ options, labels, text }: Pick<Answer, "options" | "labels" | "text">) =>
  [options.map((id, i) => labels[i] || id).join(", "), text].filter(Boolean).join("; ")

export interface Order {
  order: string[]
  /** Null while no order is saved; `seq` is 0 then. */
  login: string | null
  at: string | null
  seq: number
  /** The order in effect cannot be read by the service; `order` is the start value then. */
  unreadable?: boolean
}

/** "Remind me on <day>"; no answer. An empty day: it was taken back. */
export interface Reminder {
  day: string
  seq: number
}

/** The latest of the requests for information of one item, by its number. */
export interface Asked {
  seq: number
  /** Absent where it was taken back or cannot be read; its words are in `text`. */
  request?: Answer
  unreadable?: boolean
  /** It was taken back; the agent may have read it before. */
  withdrawn?: boolean
}

/** What a login chose for itself: the shown name, the colours and, for a reader, the order of the projects. */
export interface Profile {
  name: string
  colours: Colours
  order: string[]
  seq: number
}

/** The items that one option of a question frees. */
export interface LiftList {
  option: string
  /** Returned with an answer: the service stores it only while this list is in effect. */
  sha256: string
  items: { key: string; title: string }[]
}

export interface OwnerState {
  /** Whether the service received the login header on the state read. */
  loginHeader: boolean
  /** Each is absent where the service names none. */
  profile?: Profile
  /** The projects given to a login that reads them and writes nothing but its profile. */
  reader?: string[]
  /** The sign-out address of the login proxy. */
  signOut?: string
  /** The one item a test login saves for. */
  testKey?: string
  /** The reminders by item key, and the requests for more information; neither answers anything. */
  later?: Map<string, Reminder>
  asked?: Map<string, Asked>
  canWrite: boolean
  login: string | null
  /** The answer in effect, by item key. */
  answers: Map<string, Answer>
  /** The number of the answer in effect that the service cannot read, by item key. */
  unreadable: Map<string, number>
  order: Order
  canUndo: boolean
  /** By question key; absent when the service names no list. */
  lists?: Map<string, LiftList>
}

/** A list with an entry that cannot be read is left out whole: it is never shown in part. */
function readList(value: unknown): LiftList | null {
  const { option, sha256, items } = raw(value)
  const read = list(items).flatMap((entry): LiftList["items"] => {
    const { key, title } = raw(entry)
    return str(key) ? [{ key: str(key)!, title: str(title) ?? "" }] : []
  })
  return str(option) && str(sha256) && read.length && read.length === list(items).length ? { option: str(option)!, sha256: str(sha256)!, items: read } : null
}

/** The reminders that count, by item key: a later answer ends one, without a second write. */
export function reminding({ later, answers, unreadable }: Pick<OwnerState, "later" | "answers" | "unreadable">): Map<string, Reminder> {
  return new Map([...(later ?? [])].filter(([key, { day, seq }]) => day && seq > heldFor({ answers, unreadable }, key)))
}

/** The keys an answer is saved for, read or not. */
export const savedKeys = (state: OwnerState) => new Set([...state.answers.keys(), ...state.unreadable.keys()])

export type Unread = "missing" | "broken" | "refused"
export type StateRead = { ok: true; data: OwnerState } | { ok: false; reason: Unread }

type Get = (url: string, init?: RequestInit) => Promise<Response>

const flag = (value: unknown) => (typeof value === "boolean" ? value : null)
const delivery = (value: unknown): Delivery => (value === "confirmed" ? "confirmed" : "unconfirmed")

function readProfile(value: unknown): Profile | null {
  const p = raw(value)
  const seq = num(p.seq)
  if (seq === null) return null
  const colours = p.colours === "light" || p.colours === "dark" ? p.colours : "system"
  return { name: str(p.name) ?? "", colours, order: strings(p.order), seq }
}

/** The address that ends the login and comes back to `page`. */
export function signOutAt(address: string, page: string): string {
  const url = new URL(address)
  url.searchParams.set("rd", page)
  return url.toString()
}

export function readState(value: unknown): OwnerState {
  const file = raw(value)
  const order = raw(file.order)
  const seq = num(order.seq)
  if (typeof file.can_write !== "boolean" || !isRaw(file.answers) || !Array.isArray(order.order) || seq === null) {
    throw new Error("not the state")
  }
  const sent = ([key, entry]: [string, unknown]): [string, Answer][] => {
    const a = raw(entry)
    const [login, at, seq] = [str(a.login), str(a.at), num(a.seq)]
    if (!login || !at || seq === null) return []
    const answer = { options: strings(a.options), labels: strings(a.labels), text: typeof a.text === "string" ? a.text : "", login, at, seq }
    return [[key, { ...answer, to: str(a.to), delivery: delivery(a.delivery), itemChanged: flag(a.item_changed), ...(a.taken_at !== undefined && { takenAt: str(a.taken_at) }) }]]
  }
  const answers = Object.entries(file.answers).flatMap(sent)
  const asked = Object.entries(raw(file.asked)).flatMap(([key, entry]): [string, Asked][] => {
    const a = raw(entry)
    const seq = num(a.seq)
    if (seq === null) return []
    if (a.unreadable === true) return [[key, { seq, unreadable: true }]]
    if (a.withdrawn === true) return [[key, { seq, withdrawn: true }]]
    return sent([key, entry]).map(([, request]) => [key, { seq, request }])
  })
  const later = Object.entries(raw(file.later)).flatMap(([key, entry]): [string, Reminder][] => {
    const [day, seq] = [str(raw(entry).day), num(raw(entry).seq)]
    return seq !== null ? [[key, { day: day ?? "", seq }]] : []
  })
  const profile = readProfile(file.profile)
  const [signOut, testKey] = [str(file.sign_out), str(file.test_key)]
  const loginHeader = file.login_header === true
  const unreadable = (Array.isArray(file.unreadable) ? file.unreadable : []).flatMap((entry): [string, number][] => {
    const [key, seq] = [str(raw(entry).key), num(raw(entry).seq)]
    return key && seq !== null ? [[key, seq]] : []
  })
  const lists = Object.entries(raw(file.lists)).flatMap(([key, entry]): [string, LiftList][] => {
    const read = readList(entry)
    return read ? [[key, read]] : []
  })
  return {
    canWrite: file.can_write && (!testKey || loginHeader),
    loginHeader,
    login: str(file.login),
    answers: new Map(answers),
    unreadable: new Map(unreadable),
    order: { order: strings(order.order), login: str(order.login), at: str(order.at), seq, ...(order.unreadable === true && { unreadable: true }) },
    canUndo: file.can_undo === true,
    ...(profile && { profile }),
    ...(isRaw(file.reader) && { reader: strings(file.reader.projects) }),
    // A link of the page may lead nowhere but to a web address.
    ...(signOut && /^https?:\/\//.test(signOut) && { signOut }),
    ...(testKey && { testKey }),
    ...(later.length && { later: new Map(later) }),
    ...(asked.length && { asked: new Map(asked) }),
    ...(lists.length && { lists: new Map(lists) }),
  }
}

/** Distinguishes a refused login from an unavailable service on either read route. */
async function loadAdmitted<T>(path: string, read: (value: unknown) => T, get: Get): Promise<Loaded<T> | { ok: false; reason: "refused" }> {
  let refused = false
  const result = await loadFile(`${API}/${path}`, read, async (url, init) => {
    const response = await get(url, init)
    refused = response.status === 401 || response.status === 403
    return response
  })
  return !result.ok && refused ? { ok: false, reason: "refused" } : result
}

/** Read the current viewer's state and test whether the proxy forwards the login header. */
export const loadOwnerState = (get: Get = fetch): Promise<StateRead> =>
  loadAdmitted("state", readState, (url, init) => get(url, { ...init, headers: { [LOGIN_HEADER]: "probe" } }))

/** When and by whom the Keeper recorded the end of an item; the page's data file holds neither. */
export interface Recorded {
  answered?: { at: string; by: string | null }
  cancelled?: { at: string }
}

export function readHistory(value: unknown): Map<string, Recorded> {
  return new Map(
    Object.entries(raw(raw(value).items)).map(([key, entry]): [string, Recorded] => {
      const { answered, cancelled } = raw(entry)
      const [answeredAt, cancelledAt] = [str(raw(answered).at), str(raw(cancelled).at)]
      return [key, { ...(answeredAt && { answered: { at: answeredAt, by: str(raw(answered).by) } }), ...(cancelledAt && { cancelled: { at: cancelledAt } }) }]
    }),
  )
}

export interface PastRead {
  items: Map<string, Recorded>
  /** The service has not read the whole past yet. */
  loading: boolean
  /** When the service read what it holds; null where it does not say. */
  readAt: string | null
  /** The last reading did not succeed. */
  failed: boolean
  /** The path of the history is not passed on. */
  off?: boolean
}

/** "unread" where the service cannot say the past now; null where there is no service for it. */
export async function loadHistory(get: Get = fetch): Promise<PastRead | "unread" | "refused" | null> {
  const read = (value: unknown): PastRead => {
    const { loading, read_at, failed } = raw(value)
    return { items: readHistory(value), loading: loading === true, readAt: str(read_at), failed: failed === true }
  }
  const result = await loadAdmitted("history", read, get)
  if (result.ok) return result.data
  if (result.reason === "refused") return "refused"
  return result.reason === "missing" ? null : "unread"
}

/** The number of what is held for a key, read or not; 0 for nothing. */
const heldFor = (state: Pick<OwnerState, "answers" | "unreadable">, key: string) => state.answers.get(key)?.seq ?? state.unreadable.get(key) ?? 0

/** What is held and read by key, the higher number of the two. */
function newest<T extends { seq: number }>(held: Map<string, T> | undefined, read: Map<string, T> | undefined) {
  if (!held) return read
  const taken = new Map(read)
  for (const [key, entry] of held) if (entry.seq > (taken.get(key)?.seq ?? 0)) taken.set(key, entry)
  return taken
}

/** An order that is held, without what a reader is not given any more and with what is given now. */
function granted(held: Order, read: OwnerState): Order {
  if (!read.reader) return held
  const kept = held.order.filter((project) => read.reader!.includes(project))
  return { ...held, order: [...kept, ...read.order.order.filter((project) => !kept.includes(project))] }
}

/** A read that shows a lower number than one already held is older than it and is ignored there; both are of one viewer. */
export function merge(held: OwnerState | null, read: OwnerState): OwnerState {
  if (!held) return read
  const older = read.order.seq < held.order.seq
  let taken = read
  for (const [key, answer] of held.answers) taken = noteAnswer(taken, key, answer)
  for (const [key, seq] of held.unreadable) taken = noteUnreadable(taken, key, seq)
  const profile = (held.profile?.seq ?? 0) > (read.profile?.seq ?? 0) ? held.profile : read.profile
  const later = newest(held.later, read.later)
  const asked = newest(held.asked, read.asked)
  return { ...taken, ...(profile && { profile }), ...(later && { later }), ...(asked && { asked }), order: older ? granted(held.order, read) : read.order, canUndo: older ? held.canUndo : read.canUndo }
}

/** The service has refused a save because the question changed: what is held was not given to the new one. */
export function noteChanged(state: OwnerState, key: string): OwnerState {
  const held = state.answers.get(key)
  return held ? { ...state, answers: new Map(state.answers).set(key, { ...held, itemChanged: true }) } : state
}

/** A confirmed save replaces what is held only when its number is higher. */
export const noteOrder = (state: OwnerState, order: Order): OwnerState => (order.seq > state.order.seq ? { ...state, order } : state)
export function noteAnswer(state: OwnerState, key: string, answer: Answer): OwnerState {
  if (answer.seq <= heldFor(state, key)) return state
  const unreadable = new Map(state.unreadable)
  unreadable.delete(key)
  return { ...state, answers: new Map(state.answers).set(key, answer), unreadable }
}
/** The service has named an answer that it cannot read; it takes the place of an older one. */
export function noteUnreadable(state: OwnerState, key: string, seq: number): OwnerState {
  if (seq <= heldFor(state, key)) return state
  const answers = new Map(state.answers)
  answers.delete(key)
  return { ...state, answers, unreadable: new Map(state.unreadable).set(key, seq) }
}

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
  /** For an answer: whether the item changed after it; null where the reply does not say. */
  itemChanged: boolean | null
  /** The service cannot read what is in effect; `value` is null then. */
  unreadable: boolean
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
    return login && at && seq !== null ? { kind: "saved", login, at, seq, to: str(reply.to), delivery: delivery(reply.delivery), labels } : UNKNOWN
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
