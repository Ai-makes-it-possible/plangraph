import { describe, expect, test } from "vitest"
import { digest, loadOwnerState, merge, noteAnswer, noteOrder, readState, saveAnswer, saveOrder, undoOrder, type OwnerState } from "./owner"
import { shownParts } from "./plan"

const wire = {
  can_write: true,
  login: "alex",
  answers: {
    "alpha:Q-1": { options: ["a"], text: "", login: "alex", at: "2030-01-02T10:00:00Z", seq: 7, to: "desk", delivery: "confirmed", item_changed: true },
  },
  order: { order: ["beta", "alpha"], login: "alex", at: "2030-01-02T09:00:00Z", seq: 5 },
  can_undo: true,
}

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } })
const saved = { saved: true, value: null, login: "alex", at: "2030-01-02T10:00:00Z", seq: 9, to: "desk", delivery: "unconfirmed" }

/** A service that gives these replies in turn and keeps what it was sent; "lost" is no reply at all. */
function service(...replies: (Response | "lost")[]) {
  const sent: { url: string; method?: string; type?: string; body: string }[] = []
  const get = async (url: string, init?: RequestInit) => {
    sent.push({ url, method: init?.method, type: (init?.headers as Record<string, string>)?.["Content-Type"], body: String(init?.body ?? "") })
    const reply = replies[Math.min(sent.length, replies.length) - 1]!
    if (reply === "lost") throw new TypeError("network")
    return reply.clone()
  }
  return { sent, get }
}

describe("reading the state", () => {
  test("the fields of the spec", async () => {
    const { sent, get } = service(json(wire))
    const result = await loadOwnerState(get)
    expect(sent[0]!.url).toBe("/next/api/state")
    expect(result).toEqual({
      ok: true,
      data: {
        canWrite: true,
        login: "alex",
        canUndo: true,
        order: { order: ["beta", "alpha"], login: "alex", at: "2030-01-02T09:00:00Z", seq: 5 },
        answers: new Map([
          ["alpha:Q-1", { options: ["a"], text: "", login: "alex", at: "2030-01-02T10:00:00Z", seq: 7, to: "desk", delivery: "confirmed", itemChanged: true }],
        ]),
      },
    })
  })

  test("no saved order has the number 0 and no name", () => {
    const state = readState({ ...wire, order: { order: ["alpha"], login: null, at: null, seq: 0 } })
    expect(state.order).toEqual({ order: ["alpha"], login: null, at: null, seq: 0 })
  })

  test("missing, broken and refused are told apart", async () => {
    const reason = async (reply: Response | "lost") => (await loadOwnerState(service(reply).get)) as { reason: string }
    expect((await reason(new Response("", { status: 404 }))).reason).toBe("missing")
    expect((await reason(new Response("<html>", { headers: { "content-type": "text/html" } }))).reason).toBe("missing")
    expect((await reason(json({ can_write: true }))).reason).toBe("broken")
    expect((await reason(json({ ...wire, can_write: "yes" }))).reason).toBe("broken")
    expect((await reason("lost")).reason).toBe("broken")
    expect((await reason(json({}, 401))).reason).toBe("refused")
    expect((await reason(json({}, 403))).reason).toBe("refused")
  })

  test("an answer with a lower number than the one held is ignored, and so is an order", () => {
    const held = readState(wire)
    const older: OwnerState = readState({ ...wire, can_undo: false, answers: {}, order: { order: ["alpha"], login: "alex", at: "x", seq: 4 } })
    expect(merge(held, older)).toEqual({ ...older, order: held.order, canUndo: true, answers: held.answers })
    const newer = readState({ ...wire, order: { ...wire.order, seq: 6 }, answers: { "alpha:Q-1": { ...wire.answers["alpha:Q-1"], seq: 8 } } })
    expect(merge(held, newer)).toEqual(newer)
    // The same number is read anew: the delivery changes without a new message.
    const taken = readState(wire)
    expect(merge(readState({ ...wire, answers: { "alpha:Q-1": { ...wire.answers["alpha:Q-1"], delivery: "unconfirmed" } } }), taken)).toEqual(taken)
    expect(merge(null, older)).toBe(older)
  })
})

describe("writing", () => {
  const request = { request_id: "0b9d3c52-1111-4222-8333-944455556666", key: "alpha:Q-1", options: ["a"], text: "yes", replaces: 7, shown: "00" }

  test("each path gets a POST of exactly its fields as JSON", async () => {
    const { sent, get } = service(json(saved))
    await saveAnswer(request, { get })
    await saveOrder({ request_id: "r2", order: ["alpha"], replaces: 5 }, { get })
    await undoOrder({ request_id: "r3", replaces: 9 }, { get })
    expect(sent.map((s) => [s.url, s.method, s.type, JSON.parse(s.body)])).toEqual([
      ["/next/api/answer", "POST", "application/json", request],
      ["/next/api/order", "POST", "application/json", { request_id: "r2", order: ["alpha"], replaces: 5 }],
      ["/next/api/undo", "POST", "application/json", { request_id: "r3", replaces: 9 }],
    ])
  })

  test("saved only for saved: true", async () => {
    expect(await saveAnswer(request, { get: service(json(saved)).get })).toEqual({
      kind: "saved", login: "alex", at: "2030-01-02T10:00:00Z", seq: 9, to: "desk", delivery: "unconfirmed",
    })
    expect(await saveAnswer(request, { get: service(json({ saved: false, reason: "the keeper refused" }, 502)).get })).toEqual({
      kind: "refused", reason: "the keeper refused",
    })
    expect(await saveAnswer(request, { get: service(json({ saved: false, reason: "no" })).get })).toEqual({ kind: "refused", reason: "no" })
    expect(await saveAnswer(request, { get: service(new Response("not allowed", { status: 403 })).get })).toEqual({ kind: "refused", reason: "not allowed" })
    expect(await saveAnswer(request, { get: service(json({ saved: false, reason: "request_id was used for something else" }, 409)).get })).toEqual({
      kind: "conflict", reason: "request_id was used for something else",
    })
  })

  test("an unknown outcome repeats the identical request up to 3 times", async () => {
    for (const reply of [json({ saved: false, unknown: true }, 504), "lost" as const, new Response("<html>", { status: 502 }), json({ saved: true })]) {
      const { sent, get } = service(reply)
      let told = 0
      expect(await saveAnswer(request, { get, pauseMs: 0, onUnknown: () => told++ })).toEqual({ kind: "unknown" })
      expect(sent).toHaveLength(4)
      expect(new Set(sent.map((s) => s.body)).size).toBe(1)
      expect(told).toBe(4)
    }
    const { sent, get } = service("lost", json(saved))
    expect((await saveAnswer(request, { get, pauseMs: 0 })).kind).toBe("saved")
    expect(sent).toHaveLength(2)
  })
})

describe("what ends an uncertainty, and what is held after a save", () => {
  const request = { request_id: "0b9d3c52-1111-4222-8333-944455556666", key: "alpha:Q-1", options: ["a"], text: "yes", replaces: 7, shown: "00" }
  const page = (status: number) => new Response("<html>", { status, headers: { "content-type": "text/html" } })

  test("after an unknown outcome only a reply in the form of the service ends it", async () => {
    for (const reply of [page(404), page(502), json({}, 502), json({ reason: "bad gateway" }, 403), json({ reason: "x" }, 409)]) {
      const { sent, get } = service("lost", reply)
      expect(await saveAnswer(request, { get, pauseMs: 0 })).toEqual({ kind: "unknown" })
      expect(sent).toHaveLength(4)
      // The same holds for a request that is sent again later.
      expect(await saveAnswer(request, { get: service(reply).get, pauseMs: 0, unsure: true })).toEqual({ kind: "unknown" })
    }
    const refused = service(json({ saved: false, reason: "the keeper refused" }, 502))
    expect((await saveAnswer(request, { get: refused.get, unsure: true })).kind).toBe("refused")
    expect((await saveAnswer(request, { get: service(page(404)).get })).kind).toBe("refused")
  })

  test("a 409 carries the value in effect", async () => {
    const body = { saved: false, reason: "replaced", value: { options: ["b"], text: "t" }, login: "alex", at: "x", seq: 9, to: "desk", delivery: "confirmed" }
    expect(await saveAnswer(request, { get: service(json(body, 409)).get })).toEqual({
      kind: "conflict",
      reason: "replaced",
      inEffect: { value: body.value, login: "alex", at: "x", seq: 9, to: "desk", delivery: "confirmed" },
    })
    const none = { saved: false, reason: "replaced", value: null, login: null, at: null, seq: 0, to: null, delivery: null }
    expect(await saveAnswer(request, { get: service(json(none, 409)).get })).toMatchObject({ inEffect: { value: {}, seq: 0 } })
  })

  test("a confirmed save replaces what is held only when its number is higher", () => {
    const held = readState(wire)
    const order = { order: ["alpha"], login: "alex", at: "x", seq: 5 }
    expect(noteOrder(held, order)).toBe(held)
    expect(noteOrder(held, { ...order, seq: 6 }).order).toEqual({ ...order, seq: 6 })
    const answer = { ...held.answers.get("alpha:Q-1")!, text: "other" }
    expect(noteAnswer(held, "alpha:Q-1", answer)).toBe(held)
    expect(noteAnswer(held, "alpha:Q-1", { ...answer, seq: 8 }).answers.get("alpha:Q-1")!.text).toBe("other")
    expect(noteAnswer(held, "alpha:Q-2", answer).answers.size).toBe(2)
  })
})

describe("the question that was shown", () => {
  // The same example is a test of the service.
  const item = {
    title: "Which colour?",
    description: "Two signs.\nÄ",
    choices: { default: "blue", options: [{ id: "blue", label: "Blue", consequence: "Reads well" }, { id: "green", label: "Green" }] },
  }

  test("its digest", async () => {
    expect(await digest(shownParts(item))).toBe("c70c882c7d7f8d417f0973b40afd25cd20df3357e258d059acc35c87eedd75be")
  })

  test("raw values, the empty text for a missing one, and nothing after the default without choices", () => {
    expect(shownParts({ title: " T ", choices: null })).toEqual([" T ", "", ""])
    expect(shownParts({ description: "d", choices: { default: 3, options: [{ id: "a" }, null] } })).toEqual(["", "d", "", "a", "", "", "", "", ""])
  })

  test("a 409 that says the question changed carries the present question", async () => {
    const request = { request_id: "r", key: "alpha:Q-1", options: [], text: "yes", replaces: 0, shown: "00" }
    const body = { saved: false, changed: true, question: item }
    for (const unsure of [false, true]) {
      expect(await saveAnswer(request, { get: service(json(body, 409)).get, unsure })).toEqual({ kind: "changed", question: item })
    }
  })
})
