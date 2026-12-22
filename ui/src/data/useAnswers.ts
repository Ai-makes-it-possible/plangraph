import { useEffect, useLayoutEffect, useRef, useState } from "react"
import { dropStored, readStored, storedKeys, writeStored } from "@/lib/useStored"
import { decisionParts } from "@/model/decisionParts"
import { isRaw, list, num, raw, str, strings, type Raw } from "./check"
import { digest, noteAnswer, saveAnswer, type Answer, type AnswerRequest } from "./owner"
import type { Option } from "./plan"
import type { Owner } from "./useOwner"

const PREFIX = "plangraph-ui.answer:"

/** A draft belongs to the viewer who typed it; the viewer is null while none is known. */
const slotOf = (viewer: string | null, key: string) => JSON.stringify([viewer, key])
function partsOf(slot: string): [viewer: string | null, key: string] {
  try {
    const [viewer, key] = list(JSON.parse(slot))
    return [str(viewer), str(key) ?? ""]
  } catch {
    return [null, ""]
  }
}

/** What is chosen and typed and not confirmed yet; the only thing of an answer the tab keeps. */
export interface Draft {
  /** The chosen ones as they read when they were chosen. */
  options: Option[]
  text: string
  /** The number of the answer it was made over. */
  base: number
  /** Once "Save" was pressed: the whole request, repeated unchanged until it is confirmed. */
  request: AnswerRequest | null
  /** The request went out and whether it was saved is not known. */
  unsure: boolean
  /** The description on the page when "Save" was pressed. */
  description: string
  /** The service has said that the question changed; kept until a save is confirmed or the draft is dropped. */
  /** `differed`: a change brought another description. `hadText`: one so replaced had text of its own. */
  changed: { differed: boolean; hadText: boolean } | null
}

export type AnswerStatus =
  | { kind: "saving" }
  | { kind: "unconfirmed" }
  | { kind: "refused"; reason: string }
  | { kind: "conflict"; answer: Answer }

/** What is on the page when an answer is sent. */
export interface Sent {
  /** The chosen options that are offered now. */
  options: string[]
  /** The parts of the question. */
  shown: string[]
  description: string
}

function readDraft(slot: string): Draft | null {
  const [, key] = partsOf(slot)
  if (!key) return null
  let value: unknown
  try {
    value = JSON.parse(readStored(PREFIX + slot) ?? "null")
  } catch {
    return null
  }
  if (!isRaw(value)) return null
  const sent = raw(value.request)
  const [id, shown, replaces] = [str(sent.request_id), str(sent.shown), num(sent.replaces)]
  const request =
    id && shown && replaces !== null ? { request_id: id, key, options: strings(sent.options), text: String(sent.text ?? ""), replaces, shown } : null
  const options = list(value.options).flatMap((entry): Option[] => {
    const { id, label, consequence } = raw(entry)
    return typeof id === "string" ? [{ id, label: String(label ?? ""), consequence: String(consequence ?? "") }] : []
  })
  return {
    options,
    text: String(value.text ?? ""),
    base: num(value.base) ?? 0,
    request,
    unsure: value.unsure === true,
    description: String(value.description ?? ""),
    changed: isRaw(value.changed) ? { differed: value.changed.differed === true, hadText: value.changed.hadText === true } : null,
  }
}

const load = () =>
  new Map(
    storedKeys(PREFIX).flatMap((stored): [string, Draft][] => {
      const slot = stored.slice(PREFIX.length)
      const draft = readDraft(slot)
      return draft ? [[slot, draft]] : []
    }),
  )

interface Kept {
  drafts: Map<string, Draft>
  statuses: Map<string, AnswerStatus>
  /** Those with a request under way. */
  busy: Set<string>
}

/** The answers being given, over all pages: a request goes on when its question is left. All maps go by slot. */
export function useAnswers(owner: Owner, learn: (key: string, question: Raw) => void) {
  const [kept, setKept] = useState<Kept>(() => ({ drafts: load(), statuses: new Map(), busy: new Set() }))
  const held = useRef(kept)
  const { note, read, canWrite, viewer } = owner
  const slot = (key: string) => slotOf(viewer, key)

  const update = (change: (next: Kept) => void) => {
    const { drafts, statuses, busy } = held.current
    const next = { drafts: new Map(drafts), statuses: new Map(statuses), busy: new Set(busy) }
    change(next)
    held.current = next
    setKept(next)
  }
  const put = (at: string, draft: Draft | null) => {
    if (draft) writeStored(PREFIX + at, JSON.stringify(draft))
    else dropStored(PREFIX + at)
    update((next) => (draft ? next.drafts.set(at, draft) : next.drafts.delete(at)))
  }
  const mark = (at: string, status: AnswerStatus | null, busy = false) =>
    update((next) => {
      if (status) next.statuses.set(at, status)
      else next.statuses.delete(at)
      if (busy) next.busy.add(at)
      else next.busy.delete(at)
    })

  const send = async (key: string, page?: Sent) => {
    // The reply belongs to the viewer who sent, whoever is there when it comes.
    const own = slot(key)
    const draft = held.current.drafts.get(own)
    if (!draft || held.current.busy.has(own) || !(draft.request || page)) return
    mark(own, { kind: "saving" }, true)
    const request =
      draft.request ??
      { request_id: crypto.randomUUID(), key, options: page!.options, text: draft.text, replaces: draft.base, shown: await digest(page!.shown) }
    const sent: Draft = { ...draft, request, unsure: true, description: draft.request ? draft.description : page!.description }
    put(own, sent)
    const outcome = await saveAnswer(request, { unsure: draft.unsure, onUnknown: () => mark(own, { kind: "unconfirmed" }, true) })
    if (outcome.kind === "saved") {
      const { login, at, seq, to, delivery } = outcome
      const answer = { options: request.options, text: request.text, login, at, seq, to, delivery, itemChanged: false }
      note(viewer, (state) => noteAnswer(state, key, answer))
      put(own, null)
      mark(own, null)
      void read()
    } else if (outcome.kind === "conflict") {
      const held = outcome.inEffect
      if (held?.login && held.at && held.seq !== request.replaces) {
        const { login, at: since, seq, to, delivery } = held
        const value = raw(held.value)
        const newer = { options: strings(value.options), text: String(value.text ?? ""), login, at: since, seq, to, delivery, itemChanged: false }
        note(viewer, (state) => noteAnswer(state, key, newer))
        put(own, { ...sent, unsure: false })
        return mark(own, { kind: "conflict", answer: newer })
      }
      put(own, { ...draft, base: held?.seq ?? draft.base, request: null, unsure: false })
      mark(own, { kind: "refused", reason: outcome.reason })
    } else if (outcome.kind === "changed") {
      learn(key, outcome.question)
      const differs = (str(outcome.question.description) ?? "") !== sent.description
      // A later change adds to what earlier ones told and takes nothing away.
      const changed = {
        differed: differs || !!draft.changed?.differed,
        hadText: !!draft.changed?.hadText || (differs && decisionParts(sent.description).body !== ""),
      }
      // What was chosen may not mean the same now, so it is chosen anew.
      put(own, { ...sent, options: [], request: null, unsure: false, changed })
      mark(own, null)
    } else if (outcome.kind === "refused") {
      put(own, { ...sent, unsure: false })
      mark(own, { kind: "refused", reason: outcome.reason })
    } else {
      mark(own, { kind: "unconfirmed" })
    }
  }

  // What was typed before the viewer was known is theirs, unless they have a draft of their own.
  useLayoutEffect(() => {
    if (viewer === null) return
    for (const [at, draft] of held.current.drafts) {
      const [by, key] = partsOf(at)
      if (by !== null || held.current.drafts.has(slot(key))) continue
      put(at, null)
      put(slot(key), draft)
    }
  }, [viewer])

  // After a reload, what was not confirmed is sent again, once.
  const repeated = useRef(false)
  useEffect(() => {
    if (!canWrite || repeated.current) return
    repeated.current = true
    for (const [at, draft] of held.current.drafts) {
      const [by, key] = partsOf(at)
      if (by === viewer && draft.request) void send(key)
    }
  }, [canWrite])

  return {
    draft: (key: string) => kept.drafts.get(slot(key)),
    status: (key: string) => kept.statuses.get(slot(key)),
    busy: (key: string) => kept.busy.has(slot(key)),
    /** A changed answer is a new request. */
    change: (key: string, options: Option[], text: string) => {
      const old = held.current.drafts.get(slot(key))
      const base = old?.base ?? owner.state?.answers.get(key)?.seq ?? 0
      put(slot(key), { options, text, base, request: null, unsure: false, description: "", changed: old?.changed ?? null })
      mark(slot(key), null)
    },
    save: send,
    replace: (key: string, answer: Answer, page: Sent) => {
      const draft = held.current.drafts.get(slot(key))
      if (!draft) return
      put(slot(key), { ...draft, base: answer.seq, request: null, unsure: false })
      void send(key, page)
    },
    keep: (key: string) => {
      put(slot(key), null)
      mark(slot(key), null)
    },
  }
}

export type Answers = ReturnType<typeof useAnswers>
