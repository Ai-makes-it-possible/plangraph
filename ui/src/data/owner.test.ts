import { readFileSync } from "node:fs"
import { describe, expect, test } from "vitest"
import { loadHistory, loadOwnerState, merge, noteAnswer, noteOrder, readState, type OwnerState } from "./owner"
import { digest, saveAnswer, saveLater, saveMore, saveOrder, undoOrder } from "./send"
import { shownParts } from "./plan"

const wire = {
  can_write: true,
  login: "alex",
  answers: {
    "alpha:Q-1": { options: ["a"], labels: ["Red"], text: "", login: "alex", at: "2030-01-02T10:00:00Z", seq: 7, to: "desk", delivery: "confirmed", item_changed: true },
  },
  order: { order: ["beta", "alpha"], login: "alex", at: "2030-01-02T09:00:00Z", seq: 5 },
  can_undo: true,
}

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } })
const saved = { saved: true, value: { options: ["a"], labels: ["Red"], text: "yes" }, login: "alex", at: "2030-01-02T10:00:00Z", seq: 9, to: "desk", delivery: "unconfirmed" }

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
  test("the first read probes the login header and the owner can answer without it", async () => {
    const seen: (string | null)[] = []
    const get = async (_url: string, init?: RequestInit) => {
      seen.push(new Headers(init?.headers).get("Plangraph-Login"))
      return json({ ...wire, login_header: false })
    }
    const result = await loadOwnerState(get)
    expect(seen).toEqual(["probe"])
    expect(result).toMatchObject({ ok: true, data: { loginHeader: false, canWrite: true } })
  })

  test("the fields of the spec", async () => {
    const { sent, get } = service(json(wire))
    const result = await loadOwnerState(get)
    expect(sent[0]!.url).toBe("/next/api/state")
    expect(result).toEqual({
      ok: true,
      data: {
        canWrite: true,
        loginHeader: false,
        login: "alex",
        canUndo: true,
        order: { order: ["beta", "alpha"], login: "alex", at: "2030-01-02T09:00:00Z", seq: 5 },
        unreadable: new Map(),
        answers: new Map([
          ["alpha:Q-1", { options: ["a"], labels: ["Red"], text: "", login: "alex", at: "2030-01-02T10:00:00Z", seq: 7, to: "desk", delivery: "confirmed", itemChanged: true }],
        ]),
      },
    })
  })

  test("how far an answer got to the asker is read for the answer it names", () => {
    const way = (sent: unknown) => readState({ ...wire, ...(sent !== undefined && { sent: { "alpha:Q-1": sent } }) }).answers.get("alpha:Q-1")!.way
    expect(way({ seq: 7, state: "delivered", to: "writer", at: "2030-01-02T10:06:00Z" })).toEqual({ state: "delivered", to: "writer", at: "2030-01-02T10:06:00Z" })
    expect(way({ seq: 7, state: "saved" })).toEqual({ state: "saved", to: null, at: null })
    // Of another save, in an unknown word, or not said: nothing.
    expect([way({ seq: 6, state: "saved" }), way({ seq: 7, state: "lost" }), way(undefined)]).toEqual([undefined, undefined, undefined])
    // Delivered to nobody it names.
    expect(way({ seq: 7, state: "delivered", at: "2030-01-02T10:06:00Z" })).toBeUndefined()
  })

  test("what the service cannot read is listed by key, and whether an item changed may be left out", () => {
    const { item_changed: _, ...unsaid } = wire.answers["alpha:Q-1"]
    const state = readState({ ...wire, answers: { "alpha:Q-1": unsaid }, unreadable: [{ key: "alpha:Q-2", seq: 8 }, { key: 3 }], order: { ...wire.order, unreadable: true } })
    expect(state.answers.get("alpha:Q-1")!.itemChanged).toBeNull()
    expect(state.unreadable).toEqual(new Map([["alpha:Q-2", 8]]))
    expect(state.order.unreadable).toBe(true)
  })

  test("of a held answer and one that cannot be read the higher number stays", () => {
    const held = readState(wire)
    const unreadable = readState({ ...wire, answers: {}, unreadable: [{ key: "alpha:Q-1", seq: 8 }] })
    const taken = merge(held, unreadable)
    expect([taken.answers.has("alpha:Q-1"), taken.unreadable.get("alpha:Q-1")]).toEqual([false, 8])
    // A reading that is older than a confirmed save says nothing against it.
    const saved = noteAnswer(taken, "alpha:Q-1", { ...held.answers.get("alpha:Q-1")!, seq: 9 })
    expect([saved.answers.get("alpha:Q-1")!.seq, saved.unreadable.has("alpha:Q-1")]).toEqual([9, false])
    const late = merge(saved, unreadable)
    expect([late.answers.get("alpha:Q-1")!.seq, late.unreadable.has("alpha:Q-1")]).toEqual([9, false])
    expect(noteAnswer(taken, "alpha:Q-1", held.answers.get("alpha:Q-1")!)).toBe(taken)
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

describe("the replies of the service", () => {
  // A test of the service compares this file with what it sends.
  const table = JSON.parse(
    readFileSync(new URL("../../../rust/plangraph-cli/tests/owner_web/replies.json", import.meta.url), "utf8"),
  ) as Record<string, { status: number; body: Record<string, unknown> }>
  const request = { request_id: "r", order: ["demo"], replaces: 0 }
  const outcome = async (name: string) => saveOrder(request, { get: service(json(table[name]!.body, table[name]!.status)).get, pauseMs: 0 })

  test("history distinguishes a refused login from a temporarily failed or missing route", async () => {
    const read = (status: number) => loadHistory(service(json({}, status)).get)
    expect(await read(401)).toBe("refused")
    expect(await read(403)).toBe("refused")
    expect(await read(404)).toBeNull()
    expect(await read(504)).toBe("unread")
  })

  test("each is read as what it says", async () => {
    const states = ["state_empty", "state_guest", "state_saved", "state_unreadable"]
    const kinds: Record<string, string> = {
      saved_answer: "saved",
      saved_order: "saved",
      undone: "saved",
      conflict_none: "conflict",
      conflict_answer: "conflict",
      conflict_order: "conflict",
      conflict_unreadable: "conflict",
      used: "conflict",
      changed: "changed",
      bad_request: "refused",
      not_allowed: "refused",
      profile_not_ready: "refused",
      refused_item: "refused",
      nothing_to_undo: "refused",
      keeper_refused: "refused",
      unknown: "unknown",
    }
    // `item_changed` is no reply: it holds the cases of that flag.
    expect(Object.keys(table).sort()).toEqual([...states, ...Object.keys(kinds), "item_changed"].sort())
    for (const [name, kind] of Object.entries(kinds)) expect([name, (await outcome(name)).kind]).toEqual([name, kind])
    for (const name of states) expect(() => readState(table[name]!.body)).not.toThrow()
    expect(await outcome("conflict_order")).toMatchObject({ inEffect: { value: table.conflict_order!.body.value } })
    expect(readState(table.state_saved!.body).answers.size).toBe(1)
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
      kind: "saved", login: "alex", at: "2030-01-02T10:00:00Z", seq: 9, to: "desk", delivery: "unconfirmed", labels: ["Red"],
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

  test("a saved reply says how far the answer got where the service says it", async () => {
    const reply = { ...saved, sent: { seq: 9, state: "saved" } }
    expect(await saveAnswer(request, { get: service(json(reply)).get })).toMatchObject({ way: { state: "saved", to: null, at: null } })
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

describe("a path that is not passed on yet", () => {
  const request = { request_id: "0b9d3c52-1111-4222-8333-944455556666", key: "alpha:Q-1", day: "2030-02-01", replaces: 0 }

  // The login proxy, and a service of before, answer 404.
  test("is said to be not switched on yet", async () => {
    for (const reply of [new Response("", { status: 404 }), json({ saved: false, reason: "unknown path" }, 404)]) {
      const off = { kind: "refused", reason: "not switched on yet" }
      expect(await saveLater(request, { get: service(reply.clone()).get })).toEqual(off)
      expect(await saveMore({ ...request, text: "Which?", shown: "00" }, { get: service(reply.clone()).get })).toEqual(off)
    }
  })
})

describe("a 404 on a replay", () => {
  const request = { request_id: "0b9d3c52-1111-4222-8333-944455556666", key: "alpha:Q-1", day: "2030-02-01", replaces: 0 }

  // The first try may have been stored before the service was rolled back.
  test("says nothing of the first try, whose reply was lost", async () => {
    for (const reply of [new Response("", { status: 404 }), json({ saved: false, reason: "unknown path" }, 404)]) {
      const { sent, get } = service("lost", reply)
      expect(await saveLater(request, { get, pauseMs: 0 })).toEqual({ kind: "unknown" })
      expect(new Set(sent.map((each) => each.body)).size).toBe(1)
      expect(await saveLater(request, { get: service(reply.clone()).get, unsure: true, pauseMs: 0 })).toEqual({ kind: "unknown" })
    }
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
    const body = { saved: false, reason: "another value is in effect", value: { options: ["b"], text: "t" }, login: "alex", at: "x", seq: 9, to: "desk", delivery: "confirmed", item_changed: true }
    expect(await saveAnswer(request, { get: service(json(body, 409)).get })).toEqual({
      kind: "conflict",
      reason: "another value is in effect",
      inEffect: { value: body.value, login: "alex", at: "x", seq: 9, to: "desk", delivery: "confirmed", itemChanged: true, unreadable: false },
    })
    const none = { saved: false, reason: "another value is in effect", value: null, seq: 0 }
    expect(await saveAnswer(request, { get: service(json(none, 409)).get })).toMatchObject({ inEffect: { value: null, seq: 0 } })
    const order = { saved: false, reason: "another value is in effect", value: ["tools", "demo"], login: "alex", at: "x", seq: 3 }
    expect(await saveOrder({ request_id: "r", order: ["demo"], replaces: 0 }, { get: service(json(order, 409)).get })).toMatchObject({
      inEffect: { value: ["tools", "demo"], seq: 3 },
    })
  })

  test("after an unknown outcome a login that is not admitted tells nothing about the earlier attempt", async () => {
    for (const status of [401, 403]) {
      const reply = json({ saved: false, reason: "not allowed" }, status)
      expect(await saveAnswer(request, { get: service("lost", reply).get, pauseMs: 0 })).toEqual({ kind: "unknown" })
      expect(await saveAnswer(request, { get: service(reply).get })).toEqual({ kind: "refused", reason: "not allowed" })
    }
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
    const body = { saved: false, changed: true, reason: "the question has changed", question: item }
    for (const unsure of [false, true]) {
      expect(await saveAnswer(request, { get: service(json(body, 409)).get, unsure })).toEqual({ kind: "changed", question: item })
    }
  })
})
