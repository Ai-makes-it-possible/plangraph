import { afterEach, describe, expect, test, vi } from "vitest"
import { readState } from "./owner"
import { keptUnder, partsOf, Session, slotOf } from "./viewer"

const state = (over: Record<string, unknown> = {}) =>
  readState({ can_write: true, login: "alex", answers: {}, order: { order: ["alpha"], login: "alex", at: "x", seq: 5 }, can_undo: true, ...over })
const request = { request_id: "0b9d3c52-1111-4222-8333-944455556666", order: ["alpha"], replaces: 5 }
const reply = (body: unknown, status: number) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } })
const unknown = () => reply({ saved: false, unknown: true }, 504)

afterEach(() => vi.useRealTimers())

/** A session of the owner, and a service that answers with these in turn. */
function session(...replies: (() => Response)[]) {
  let sent = 0
  const made = new Session(async () => replies[Math.min(sent++, replies.length - 1)]!())
  made.read(state())
  return { made, sent: () => sent }
}

describe("the one viewer", () => {
  test("its number rises only with another login or another right to write", () => {
    const made = new Session()
    expect(made.viewer).toEqual({ n: 0, login: null, canWrite: false })
    made.read(state())
    made.read(state({ order: { order: ["beta"], login: "alex", at: "x", seq: 6 } }))
    expect(made.viewer).toEqual({ n: 1, login: "alex", canWrite: true })
    made.read(state({ can_write: false }))
    expect(made.viewer.n).toBe(2)
    made.read(state({ login: "sam" }))
    expect(made.viewer).toEqual({ n: 3, login: "sam", canWrite: true })
  })

  test("nothing read for one viewer is held for the next", () => {
    for (const over of [{ login: "sam" }, { can_write: false }]) {
      const made = new Session()
      made.read(state())
      const next = state({ ...over, order: { order: [], login: null, at: null, seq: 0 }, can_undo: false })
      made.read(next)
      expect(made.state).toBe(next)
    }
  })

  test("a viewer is ended once, by a refusal of its own requests only", () => {
    const made = new Session()
    made.read(state())
    expect(made.end(0)).toBe(false)
    expect(made.end(1)).toBe(true)
    expect([made.viewer, made.state]).toEqual([{ n: 2, login: null, canWrite: false }, null])
    expect(made.end(2)).toBe(false)
  })

  test("what the service confirms to a former viewer is not taken in", () => {
    const made = new Session()
    made.read(state())
    const service = made.service()
    made.read(state({ login: "sam" }))
    expect(service.current()).toBe(false)
    const held = made.state
    service.note((old) => ({ ...old, canUndo: false }))
    expect(made.state).toBe(held)
  })

  test("only one who is known and may write has a place to keep things", () => {
    expect(keptUnder({ n: 0, login: null, canWrite: false })).toBeNull()
    expect(keptUnder({ n: 1, login: "alex", canWrite: false })).toBeNull()
    expect(keptUnder({ n: 1, login: "alex", canWrite: true })).toBe("alex")
    expect(partsOf(slotOf("alex", "alpha:Q-1"))).toEqual(["alex", "alpha:Q-1"])
    for (const old of ["alpha:Q-1", JSON.stringify([null, "alpha:Q-1"]), JSON.stringify(["alex"])]) expect(partsOf(old)).toBeNull()
  })
})

describe("what a request of a viewer does", () => {
  test("a 401 or 403 ends the viewer, also on a retry", async () => {
    for (const status of [401, 403]) {
      for (const replies of [[() => reply({ saved: false, reason: "not allowed" }, status)], [unknown, () => new Response("", { status })]]) {
        const { made, sent } = session(...replies)
        const ended = vi.fn()
        await made.service(ended).order(request, { pauseMs: 0 })
        expect([made.viewer.login, made.state, ended.mock.calls.length, sent()]).toEqual([null, null, 1, replies.length])
      }
    }
  })

  test("a change of viewer stops every retry and its timer before the next send", async () => {
    vi.useFakeTimers()
    for (const change of [
      (made: Session) => made.read(state({ login: "sam" })),
      (made: Session) => made.read(state({ can_write: false })),
      (made: Session) => made.end(made.viewer.n),
    ]) {
      const { made, sent } = session(unknown)
      const outcome = made.service().order(request, {})
      await vi.advanceTimersByTimeAsync(0)
      expect([sent(), vi.getTimerCount()]).toEqual([1, 1])
      change(made)
      expect(await outcome).toEqual({ kind: "unknown" })
      expect(vi.getTimerCount()).toBe(0)
      await vi.advanceTimersByTimeAsync(10_000)
      expect(sent()).toBe(1)
    }
  })

  test("nothing is sent for a viewer who is gone already", async () => {
    const { made, sent } = session(unknown)
    const service = made.service()
    made.read(state({ login: "sam" }))
    await service.order(request, {})
    expect(sent()).toBe(0)
  })
})
