/** A stub of the four paths below /next/api as docs/specs/PG-ANSWER-UI.md describes them. */
import { createHash } from "node:crypto"
import type { Page, Route } from "@playwright/test"
import type { FixtureItem } from "./fixtures.ts"

export const LOGIN = "alex"
export const AT = "2030-01-02T10:00:00Z"
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/
const FIELDS: Record<string, string[]> = {
  answer: ["key", "options", "replaces", "request_id", "shown", "text"],
  order: ["order", "replaces", "request_id"],
  undo: ["replaces", "request_id"],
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

export interface StoredAnswer {
  options: string[]
  text: string
  login: string
  at: string
  seq: number
  to: string
  delivery: "confirmed" | "unconfirmed"
  item_changed: boolean
}

export class Stub {
  canWrite = true
  login = LOGIN
  order: { order: string[]; login: string | null; at: string | null; seq: number } = { order: [], login: null, at: null, seq: 0 }
  answers: Record<string, StoredAnswer> = {}
  /** The items as the keeper holds them now; an answer is checked against them. */
  items: FixtureItem[] = []
  /** Every write as it arrived. */
  posts: { path: string; text: string; body: Record<string, unknown> }[] = []
  reads = 0
  /** Writes that did not have the form of the spec; a test expects none. */
  wrong: string[] = []
  /** The next writes: refused by the keeper, stored with the reply lost, nothing stored and the reply lost, or answered by something else than the service. */
  fail: ("refuse" | "lost" | "unsent" | "gone")[] = []
  /** Replies to writes wait for this. */
  gate: Promise<void> | null = null
  /** A status that every request gets instead. */
  down: number | null = null
  /** A status that reading the state gets instead. */
  unread: number | null = null
  private seq = 100
  private previous: string[] | null = null
  private rows = new Map<string, { text: string; reply: object }>()

  async attach(page: Page) {
    await page.route("**/next/api/**", (route) => this.handle(route))
  }

  /** Writes of another browser of the owner. */
  saveElsewhere(order: string[]) {
    this.previous = this.order.order
    this.order = { order, login: this.login, at: AT, seq: ++this.seq }
    return this.order.seq
  }
  answerElsewhere(key: string, options: string[], text = "", over: Partial<StoredAnswer> = {}) {
    const answer = { options, text, login: this.login, at: AT, seq: ++this.seq, to: "desk", delivery: "unconfirmed" as const, item_changed: false, ...over }
    this.answers[key] = answer
    return answer
  }

  private async handle(route: Route) {
    const request = route.request()
    const path = new URL(request.url()).pathname.replace("/next/api/", "")
    const reply = (status: number, body: object) => route.fulfill({ status, contentType: "application/json", body: JSON.stringify(body) })
    if (this.down !== null) return route.fulfill({ status: this.down, body: "" })
    if (path === "state" && request.method() === "GET") {
      this.reads++
      if (this.unread !== null) return route.fulfill({ status: this.unread, body: "" })
      return reply(200, { can_write: this.canWrite, login: this.login, answers: this.answers, order: this.order, can_undo: this.previous !== null })
    }
    if (request.method() !== "POST" || !FIELDS[path]) return reply(404, {})
    const text = request.postData() ?? ""
    const body = JSON.parse(text) as Record<string, unknown>
    this.posts.push({ path, text, body })
    const type = (await request.allHeaders())["content-type"]
    if (type !== "application/json" || String(Object.keys(body).sort()) !== String(FIELDS[path]) || !UUID.test(String(body.request_id))) {
      this.wrong.push(`${path} ${type} ${text}`)
      return reply(400, { saved: false, reason: "not the form of the spec" })
    }
    await this.gate
    if (!this.canWrite) return reply(403, { saved: false, reason: "not allowed" })
    const [status, result] = this.write(path, text, body)
    return reply(status, result)
  }

  /** The value in effect in the form of a saved answer. */
  private inEffect(path: string, key: string) {
    const none = { value: null, login: null, at: null, seq: 0, to: null, delivery: null }
    if (path === "answer") {
      const answer = this.answers[key]
      if (!answer) return none
      const { options, text, login, at, seq, to, delivery } = answer
      return { value: { options, text }, login, at, seq, to, delivery }
    }
    const { order, login, at, seq } = this.order
    return seq ? { value: { order }, login, at, seq, to: "owner-log", delivery: "unconfirmed" } : none
  }

  private write(path: string, text: string, body: Record<string, unknown>): [number, object] {
    const id = `${path} ${body.request_id}`
    const stored = this.rows.get(id)
    if (stored) return stored.text === text ? [200, stored.reply] : [409, { saved: false, reason: "request_id was used for something else" }]
    const key = String(body.key)
    if (path === "answer") {
      const item = this.items.find((i) => i.key === key)
      if (!item) return [400, { saved: false, reason: "no such item" }]
      if (digestOf(item) !== body.shown) {
        const question = { title: item.title, description: item.description, choices: item.choices }
        return [409, { saved: false, changed: true, question }]
      }
      if ((body.options as string[]).length > 1 && !severalAllowed(item)) return [400, { saved: false, reason: "only one option can be chosen" }]
    }
    const current = path === "answer" ? (this.answers[key] ?? { seq: 0 }) : this.order
    if (body.replaces !== current.seq) return [409, { saved: false, reason: "replaced meanwhile", ...this.inEffect(path, key) }]
    const failure = this.fail.shift()
    if (failure === "refuse") return [502, { saved: false, reason: "the keeper refused" }]
    if (failure === "unsent") return [504, { saved: false, unknown: true }]
    if (failure === "gone") return [404, {}]
    let value: object
    let to = "owner-log"
    if (path === "answer") {
      const answer = this.answerElsewhere(key, body.options as string[], String(body.text))
      value = { options: answer.options, text: answer.text }
      to = answer.to
    } else {
      const next = path === "order" ? (body.order as string[]) : (this.previous ?? [])
      this.saveElsewhere(next)
      value = { order: next }
    }
    const result = { saved: true, value, login: this.login, at: AT, seq: this.seq, to, delivery: "unconfirmed" }
    this.rows.set(id, { text, reply: result })
    return failure === "lost" ? [504, { saved: false, unknown: true }] : [200, result]
  }
}
