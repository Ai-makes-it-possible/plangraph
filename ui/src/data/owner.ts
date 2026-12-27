import { isRaw, list, num, raw, str, strings } from "./check"
import { loadFile, type Loaded } from "./load"
import { readEditBounds, readWishes, type EditBounds, type SettingWish } from "./settings"
import type { Colours } from "@/shell/theme"

/** The paths of the service that saves under the owner's login (docs/specs/PG-ANSWER-UI.md). */
export const API = "/next/api"
export const LOGIN_HEADER = "Plangraph-Login"

export type Delivery = "confirmed" | "unconfirmed"

/** How far a saved answer got to the session that asked. */
export interface Way {
  state: "saved" | "delivered" | "taken" | "overseer"
  /** The asker's role and the time, for `delivered` and `taken`. */
  to: string | null
  at: string | null
}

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
  /** Absent where the service sends no line to the asker, and for a reader. */
  way?: Way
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
  language?: string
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
  editableSettings?: Map<string, EditBounds>
  settings?: Map<string, SettingWish>
  settingsUnreadable?: boolean
  /** The projects given to a login that reads them and writes nothing but its profile. */
  reader?: string[]
  /** The sign-out address of the login proxy. */
  signOut?: string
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

export type Get = (url: string, init?: RequestInit) => Promise<Response>

export const flag = (value: unknown) => (typeof value === "boolean" ? value : null)
export const delivery = (value: unknown): Delivery => (value === "confirmed" ? "confirmed" : "unconfirmed")

/** The state of the line about the answer with the number `seq`; nothing of another one. */
export function wayOf(value: unknown, seq: number): { way?: Way } {
  const entry = raw(value)
  const state = (["saved", "delivered", "taken", "overseer"] as const).find((name) => name === entry.state)
  const to = str(entry.to)
  // A line that was delivered names who got it.
  const whole = state !== "delivered" || !!to
  return state && whole && num(entry.seq) === seq ? { way: { state, to, at: str(entry.at) } } : {}
}

function readProfile(value: unknown): Profile | null {
  const p = raw(value)
  const seq = num(p.seq)
  if (seq === null) return null
  const colours = p.colours === "light" || p.colours === "dark" ? p.colours : "system"
  return { name: str(p.name) ?? "", colours, order: strings(p.order), seq, ...(typeof p.language === "string" && { language: p.language }) }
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
  const ways = raw(file.sent)
  const answers = Object.entries(file.answers)
    .flatMap(sent)
    .map(([key, answer]): [string, Answer] => [key, { ...answer, ...wayOf(ways[key], answer.seq) }])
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
  const signOut = str(file.sign_out)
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
    canWrite: file.can_write,
    loginHeader,
    login: str(file.login),
    answers: new Map(answers),
    unreadable: new Map(unreadable),
    order: { order: strings(order.order), login: str(order.login), at: str(order.at), seq, ...(order.unreadable === true && { unreadable: true }) },
    canUndo: file.can_undo === true,
    ...(profile && { profile }),
    ...(file.can_write && isRaw(file.editable_settings) && { editableSettings: readEditBounds(file.editable_settings) }),
    ...(file.can_write && isRaw(file.settings) && { settings: readWishes(file.settings) }),
    ...(file.can_write && file.settings_unreadable === true && { settingsUnreadable: true }),
    ...(isRaw(file.reader) && { reader: strings(file.reader.projects) }),
    // A link of the page may lead nowhere but to a web address.
    ...(signOut && /^https?:\/\//.test(signOut) && { signOut }),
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
  const settings = read.settings ? newest(held.settings, read.settings) : undefined
  return { ...taken, ...(profile && { profile }), ...(later && { later }), ...(asked && { asked }), ...(settings && { settings }), order: older ? granted(held.order, read) : read.order, canUndo: older ? held.canUndo : read.canUndo }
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
