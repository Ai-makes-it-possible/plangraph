/** A stub of the four paths below /next/api. Its replies have the form of the service's, from `REPLIES`. */
import { createHash } from "node:crypto"
import { readFileSync } from "node:fs"
import type { Page, Route } from "@playwright/test"
import type { FixtureItem } from "./fixtures.ts"

/** One reply of each kind; a test of the service compares the file with what it sends. */
const REPLIES = JSON.parse(
  readFileSync(new URL("../../../rust/plangraph-cli/tests/owner_web/replies.json", import.meta.url), "utf8"),
) as Record<string, { status: number; body: Record<string, unknown> }>

type Sent = [number, object]
/** The reply of one kind, with the values of this stub. */
const say = (kind: string, over: Record<string, unknown> = {}): Sent => [REPLIES[kind]!.status, { ...REPLIES[kind]!.body, ...over }]

/** The start order of the configuration; the state names it while none is saved. */
const START_ORDER = ["harbour"]

export const LOGIN = "alex"
export const AT = "2030-01-02T10:00:00Z"
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/
const FIELDS: Record<string, string[]> = {
  answer: ["key", "options", "replaces", "request_id", "shown", "text"],
  later: ["day", "key", "replaces", "request_id"],
  more: ["key", "replaces", "request_id", "shown", "text"],
  order: ["order", "replaces", "request_id"],
  undo: ["replaces", "request_id"],
  profile: ["colours", "name", "order", "replaces", "request_id"],
}

/** The digest of what an item asks, as the service computes it from its raw values. */
export function digestOf(item: Record<string, unknown>) {
  const text = (value: unknown) => (typeof value === "string" ? value : "")
  const choices = (item.choices ?? {}) as { default?: unknown; options?: Record<string, unknown>[] }
  const options = (choices.options ?? []).flatMap((o) => [text(o.id), text(o.label), text(o.consequence)])
  const parts = [text(item.title), text(item.description), text(choices.default), ...options]
  return createHash("sha256").update(parts.join("\u001f"), "utf8").digest("hex")
}

/** `choices.multiple` decides; without it, the one line of the block. */
function severalAllowed(item: Record<string, unknown>) {
  const multiple = (item.choices as { multiple?: unknown } | undefined)?.multiple
  if (multiple !== undefined && multiple !== null) return multiple === true
  const lines = String(item.description ?? "").split(/\r?\n/).map((line) => line.trim())
  const at = lines.indexOf("Decision parts:")
  if (at < 0 || at !== lines.lastIndexOf("Decision parts:")) return false
  const end = lines.indexOf("", at)
  const found = lines.slice(at + 1, end < 0 ? undefined : end).filter((line) => line.startsWith("Several answers:"))
  return found.length === 1 && found[0] === "Several answers: yes"
}

/** JSON with the names of every object in order, as the service sorts them before its digest. */
const sorted = (value: unknown): string =>
  Array.isArray(value)
    ? `[${value.map(sorted).join(",")}]`
    : value && typeof value === "object"
      ? `{${Object.keys(value).sort().map((name) => `${JSON.stringify(name)}:${sorted((value as Record<string, unknown>)[name])}`).join(",")}}`
      : (JSON.stringify(value) ?? "null")

/** What the service keeps of the item an answer is given to: its epoch and the parts of its digest. */
const given = (item: Record<string, unknown>) => sorted([item.epoch ?? 0, item.title ?? null, item.description ?? null, item.choices ?? null, severalAllowed(item)])

/** The words the service stores for the chosen options. */
function labelsOf(item: Record<string, unknown> | undefined, options: string[]) {
  const offered = ((item?.choices ?? {}) as { options?: { id: string; label: string }[] }).options ?? []
  return options.map((id) => offered.find((o) => o.id === id)?.label ?? (id === "done" ? "Done" : ""))
}

export interface StoredAnswer {
  options: string[]
  labels: string[]
  text: string
  login: string
  at: string
  seq: number
  to: string
  delivery: "confirmed" | "unconfirmed"
  item_changed: boolean
  /** A service of before says none. */
  taken_at?: string | null
}

export class Stub {
  canWrite = true
  login = LOGIN
  /** Whether the running sidecar forwards the page's login header. */
  forwardLogin = true
  /** Who is signed in: none of these is named unless a test sets it. */
  signOut?: string
  reader?: string[]
  profile?: { name: string; colours: string; language?: string; order: string[]; seq: number }
  order: { order: string[]; login: string | null; at: string | null; seq: number } = { order: START_ORDER, login: null, at: null, seq: 0 }
  answers: Record<string, StoredAnswer> = {}
  /** Reminders and requests for information by item key; neither is an answer. */
  later: Record<string, { day: string; seq: number }> = {}
  requests: Record<string, Partial<StoredAnswer> & { seq: number; unreadable?: boolean; withdrawn?: boolean }> = {}
  /** The next reads of the history say that older entries are still loading, and hold none. */
  historyLoading = 0
  /** As many reads of the history after those fail, as when the service cannot read the change log. */
  historyBroken = 0
  /** As many reads after those are answered as by a page without the service. */
  historyMissing = 0
  /** As many reads after those give what is held and say that the last reading failed. */
  historyStale = 0
  /** How often the history was asked for, and when the service says it read what it holds. */
  historyReads = 0
  /** How long an answer to the history takes once it is counted, in milliseconds. */
  historySlow = 0
  historyReadAt?: string
  /** When the keeper recorded the end of an item, by key. */
  history: Record<string, { answered?: { at: string; by: string }; cancelled?: { at: string } }> = {}
  /** What each answer was given to, by its number. */
  private asked = new Map<number, string>()
  /** A service of before the words: it names no labels, and no `item_changed` on a 409. */
  older = false
  /** A service that cannot say whether an item changed: it leaves `item_changed` out. */
  unchecked = false
  /** Answers the service cannot read, by item key, with the number of each. */
  unreadable: Record<string, number> = {}
  /** The service cannot read the order in effect. */
  orderUnreadable = false
  /** The next reads of the state: each is answered once `after` is over, with `status` if it has one. */
  heldReads: { status: number | null; after: Promise<void> }[] = []
  /** How far the line about each answer got to the asker, by item key; none while unset. */
  sent?: Record<string, { seq: number; state: string; to?: string; at?: string }>
  /** The items as the keeper holds them now; an answer is checked against them. */
  items: FixtureItem[] = []
  /** The lift lists of the keeper, by question key. */
  lists: Record<string, { option: string; sha256: string; items: { key: string; title: string }[] }> = {}
  /** Every write as it arrived, with the login it names. */
  posts: { path: string; text: string; body: Record<string, unknown>; login?: string }[] = []
  reads = 0
  /** Writes that did not have the form of the spec; a test expects none. */
  wrong: string[] = []
  /** The next writes: refused by the keeper, stored with the reply lost, nothing stored and the reply lost, or answered by something else than the service. */
  fail: ("refuse" | "lost" | "unsent" | "gone")[] = []
  /** Paths that the login proxy does not pass on: it answers them 404 itself. */
  unpassed: string[] = []
  /** Reminders and requests are stored, and their replies are lost. */
  silent = false
  /** Replies to writes wait for this. */
  gate: Promise<void> | null = null
  /** A status that every request gets instead. */
  down: number | null = null
  /** A status that reading the state gets instead. */
  unread: number | null = null
  /** 401 or 403: every write gets it, and nothing of it is stored. */
  shut: number | null = null
  private others = new Map<string, Pick<Stub, "answers" | "order"> & { previous: string[] | null }>()
  private seq = 100
  private previous: string[] | null = null
  private rows = new Map<string, { text: string; reply: Sent }>()

  async attach(page: Page) {
    await page.route("**/next/api/**", (route) => this.handle(route))
  }

  /** Another login, with data of its own, takes over or comes back. */
  become(login: string) {
    this.others.set(this.login, { answers: this.answers, order: this.order, previous: this.previous })
    const data = this.others.get(login) ?? { answers: {}, order: { order: START_ORDER, login: null, at: null, seq: 0 }, previous: null }
    this.login = login
    this.answers = data.answers
    this.order = data.order
    this.previous = data.previous
  }

  /** Writes of another browser of the owner. */
  saveElsewhere(order: string[], login = this.login) {
    this.orderUnreadable = false
    this.previous = this.order.order
    this.order = { order, login, at: AT, seq: ++this.seq }
    return this.order.seq
  }
  answerElsewhere(key: string, options: string[], text = "", over: Partial<StoredAnswer> = {}) {
    const item = this.items.find((i) => i.key === key)
    const answer = { options, labels: labelsOf(item, options), text, login: this.login, at: AT, seq: ++this.seq, to: "desk", delivery: "unconfirmed" as const, item_changed: false, ...over }
    this.answers[key] = answer
    delete this.unreadable[key]
    if (item) this.asked.set(answer.seq, given(item))
    return answer
  }

  /** A newer program writes an answer this service cannot read. */
  unreadableElsewhere(key: string) {
    delete this.answers[key]
    return (this.unreadable[key] = ++this.seq)
  }

  /** By the rule of the service: another epoch or digest, or no item any more. */
  changed(key: string) {
    const answer = this.answers[key]!
    const item = this.items.find((i) => i.key === key)
    const then = this.asked.get(answer.seq)
    return answer.item_changed || !item || (then !== undefined && given(item) !== then)
  }

  /** The words of an answer as this service sends them; an older one has none. */
  private words({ options, labels, text }: StoredAnswer) {
    return this.older ? { options, text } : { options, labels, text }
  }

  /** What the service adds for who is signed in. */
  private signedIn(): Record<string, unknown> {
    const { signOut, reader, profile } = this
    return {
      ...(signOut && { sign_out: signOut }),
      ...(reader && { reader: { projects: reader } }),
      ...(profile && { profile }),
    }
  }

  /** The signed-in state and whether the probe header reached the service. */
  private state(login_header: boolean): Sent {
    // Another login than the owner's gets the same fields, all empty; a reader also their projects.
    if (!this.canWrite) {
      // Of the saved order only what is still given counts, and only that gives the order its number.
      const given = this.reader ?? []
      const kept = (this.profile?.order ?? []).filter((project) => given.includes(project))
      const all = [...kept, ...given.filter((project) => !kept.includes(project))]
      const order = this.reader && { order: { order: all, login: null, at: null, seq: kept.length ? this.profile!.seq : 0 } }
      return say("state_guest", { login: this.login, login_header, ...order, ...this.signedIn() })
    }
    const { login, order } = this
    const answers = Object.fromEntries(
      Object.entries(this.answers).map(([key, answer]) => {
        const { labels, ...rest } = answer
        return [key, { ...rest, ...(!this.older && { labels }), item_changed: this.unchecked ? undefined : this.changed(key) }]
      }),
    )
    const unreadable = Object.entries(this.unreadable).map(([key, seq]) => ({ key, seq }))
    return say("state_saved", {
      login,
      login_header,
      answers,
      editable_settings: { "demo.toml#limit": { min: 1, max: 20 } },
      ...(Object.keys(this.lists).length && { lists: this.lists }),
      ...(unreadable.length && { unreadable }),
      ...(this.sent && { sent: this.sent }),
      later: this.later,
      asked: this.requests,
      order: this.orderUnreadable ? { order: START_ORDER, login: null, at: null, seq: order.seq, unreadable: true } : order,
      can_undo: !this.orderUnreadable && this.previous !== null,
      ...this.signedIn(),
    })
  }

  /** Simulate the proxy forwarding the login header and apply the service's write admission. */
  private async handle(route: Route) {
    const request = route.request()
    const path = new URL(request.url()).pathname.replace("/next/api/", "")
    const reply = ([status, body]: Sent) => route.fulfill({ status, contentType: "application/json", body: JSON.stringify(body) })
    if (this.down !== null) return route.fulfill({ status: this.down, body: "" })
    if (this.unpassed.includes(path)) return route.fulfill({ status: 404, body: "" })
    const headers = await request.headersArray()
    const loginHeaders = this.forwardLogin ? headers.filter(({ name }) => name.toLowerCase() === "plangraph-login") : []
    const loginHeader = loginHeaders[0]?.value
    if (path === "state" && request.method() === "GET") {
      this.reads++
      const held = this.heldReads.shift()
      await held?.after
      const status = held ? held.status : this.unread
      if (status !== null) return route.fulfill({ status, body: "" })
      return reply(this.state(loginHeader !== undefined))
    }
    if (path === "history" && request.method() === "GET") {
      this.historyReads++
      if (this.historySlow) await new Promise((done) => setTimeout(done, this.historySlow))
      if (this.historyLoading-- > 0) return reply([200, { items: {}, loading: true }])
      if (this.historyMissing-- > 0) return route.fulfill({ status: 404, body: "" })
      if (this.historyBroken-- > 0) return route.fulfill({ status: 504, body: "" })
      const stale = this.historyStale-- > 0
      return reply([200, { items: this.history, ...(this.historyReadAt && { read_at: this.historyReadAt }), ...(stale && { failed: true }) }])
    }
    if (request.method() !== "POST" || !FIELDS[path]) return reply([404, { saved: false, reason: "unknown path" }])
    const text = request.postData() ?? ""
    const body = JSON.parse(text) as Record<string, unknown>
    const post: Stub["posts"][number] = { path, text, body }
    this.posts.push(post)
    const type = headers.find(({ name }) => name.toLowerCase() === "content-type")?.value
    post.login = loginHeader
    if (this.shut !== null) return reply([this.shut, REPLIES.not_allowed!.body])
    const owner = this.canWrite
    const may = owner || (!!this.reader && path === "profile")
    if (!may) return reply(say("not_allowed"))
    if (loginHeader !== undefined) {
      if (loginHeaders.length !== 1 || loginHeader !== this.login) return reply(say("not_allowed"))
    } else {
      if (path === "profile") return reply(say("profile_not_ready"))
      if (!owner) return reply(say("not_allowed"))
    }
    // An answer names the hash of a lift list only when one was on the page.
    const fields = Object.keys(body).filter((name) => (path !== "answer" || name !== "lift_shown") && (path !== "profile" || name !== "language"))
    if (type !== "application/json" || String(fields.sort()) !== String(FIELDS[path]) || !UUID.test(String(body.request_id))) {
      this.wrong.push(`${path} ${type} ${text}`)
      return reply(say("bad_request"))
    }
    const admitted = this.login
    await this.gate
    return reply(this.write(path, text, body, admitted))
  }

  /** The value in effect, as a 409 names it. */
  private inEffect(path: string, key: string): Sent {
    if (path === "answer") {
      const answer = this.answers[key]
      if (this.unreadable[key]) return say("conflict_unreadable", { seq: this.unreadable[key] })
      if (!answer) return say("conflict_none")
      const { login, at, seq, to, delivery } = answer
      const [status, body] = say("conflict_answer", { value: this.words(answer), login, at, seq, to, delivery, item_changed: this.changed(key) })
      if (this.older || this.unchecked) delete (body as Record<string, unknown>).item_changed
      return [status, body]
    }
    const { order, login, at, seq } = this.order
    if (this.orderUnreadable) return say("conflict_unreadable", { seq })
    return seq ? say("conflict_order", { value: order, login, at, seq }) : say("conflict_none")
  }

  /** A reminder or a request for information, in a chain of its own. */
  private aside(path: string, body: Record<string, unknown>, login: string): Sent {
    const key = String(body.key)
    const held = path === "later" ? this.later[key] : this.requests[key]
    if (body.replaces !== (held?.seq ?? 0)) return [409, { saved: false, reason: "another value is in effect", value: null, seq: held?.seq ?? 0 }]
    const item = this.items.find((i) => i.key === key)!
    const seq = ++this.seq
    const value = path === "later" ? { day: String(body.day) } : { text: String(body.text) }
    if (path === "later") this.later[key] = { day: String(body.day), seq }
    else {
      if (digestOf(item) !== body.shown) {
        const { title = null, description = null, choices = null } = item
        return say("changed", { question: { title, description, choices } })
      }
      this.requests[key] = body.text
        ? { options: [], labels: [], text: String(body.text), login, at: AT, seq, to: "desk", delivery: "unconfirmed", item_changed: false }
        : { seq, withdrawn: true }
    }
    return [200, { saved: true, value, login, at: AT, seq, to: "desk", delivery: "unconfirmed" }]
  }

  private write(path: string, text: string, body: Record<string, unknown>, login: string): Sent {
    const id = `${path} ${body.request_id}`
    const stored = this.rows.get(id)
    if (stored && this.silent) return say("unknown")
    if (stored) return stored.text === text ? stored.reply : say("used")
    if (path === "profile") {
      const held = this.profile?.seq ?? 0
      if (body.replaces !== held) return [409, { saved: false, reason: "another value is in effect", value: this.profile ?? null, seq: held }]
      const seq = ++this.seq
      const language = typeof body.language === "string" ? body.language : this.profile?.language
      const value = { name: String(body.name), colours: String(body.colours), order: body.order as string[], ...(language !== undefined && { language }) }
      this.profile = { ...value, seq }
      return [200, { saved: true, value, login, at: AT, seq, to: null, delivery: "unconfirmed" }]
    }
    if (path === "later" || path === "more") {
      const reply = this.aside(path, body, login)
      if (reply[0] === 200) this.rows.set(id, { text, reply })
      return this.silent ? say("unknown") : reply
    }
    const key = String(body.key)
    const item = this.items.find((i) => i.key === key)
    if (path === "answer" && !item) return say("refused_item", { reason: "no such item" })
    const current = path === "answer" ? (this.answers[key] ?? { seq: this.unreadable[key] ?? 0 }) : this.order
    if (body.replaces !== current.seq) return this.inEffect(path, key)
    if (path === "answer") {
      if (digestOf(item!) !== body.shown || body.lift_shown !== this.lists[key]?.sha256) {
        const { title = null, description = null, choices = null } = item!
        return say("changed", { question: { title, description, choices } })
      }
      if ((body.options as string[]).length > 1 && !severalAllowed(item!)) return say("refused_item", { reason: "the item takes one option" })
    }
    if (path === "undo" && this.previous === null) return say("nothing_to_undo")
    const failure = this.fail.shift()
    if (failure === "refuse") return say("keeper_refused", { reason: "the keeper refused" })
    if (failure === "unsent") return say("unknown")
    // Something else than the service answers.
    if (failure === "gone") return [404, {}]
    let result: Sent
    if (path === "answer") {
      const answer = this.answerElsewhere(key, body.options as string[], String(body.text), { login })
      result = say("saved_answer", { value: this.words(answer), login, at: AT, seq: this.seq, to: answer.to })
    } else {
      const next = path === "order" ? (body.order as string[]) : this.previous!
      this.saveElsewhere(next, login)
      result = say(path === "order" ? "saved_order" : "undone", { value: next, login, at: AT, seq: this.seq })
    }
    this.rows.set(id, { text, reply: result })
    return failure === "lost" ? say("unknown") : result
  }
}
