import { useEffect, useRef, useState } from "react"
import { dropStored, readStored, storedKeys, writeStored } from "@/lib/useStored"
import { decisionParts } from "@/model/decisionParts"
import { isRaw, list, num, raw, str, strings, type Raw } from "./check"
import { noteAnswer, noteChanged, noteUnreadable, type Answer } from "./owner"
import { digest, type AnswerRequest } from "./send"
import type { Option } from "./plan"
import type { Owner } from "./useOwner"
import { keptUnder, partsOf, slotOf } from "./viewer"

const PREFIX = "plangraph-ui.answer:"

/** What is chosen and typed and not confirmed yet; the only thing of an answer the tab keeps. */
export interface Draft {
  /** The chosen ones as they read when they were chosen. */
  options: Option[]
  text: string
  /** The hash of the lift list on the page when the options were chosen. */
  lift?: string
  /** The number of the answer it was made over. */
  base: number
  /** Once "Save" was pressed: the whole request, repeated unchanged until it is confirmed. */
  request: AnswerRequest | null
  /** The request went out and whether it was saved is not known. */
  unsure: boolean
  /** The description on the page when "Save" was pressed. */
  description: string
  /** The description on the page when the draft was begun; null where that is not kept. */
  begun: string | null
  /** The service has said that the question changed; kept until a save is confirmed or the draft is dropped. */
  /** `differed`: a change brought another description. `hadText`: one so replaced had text of its own. */
  changed: { differed: boolean; hadText: boolean } | null
}

/** How the question differs from the one the draft was begun with, by the service's word or the text on the page. */
export function changeOf(draft: Draft | undefined, description: string): Draft["changed"] {
  if (!draft || draft.begun === null || draft.begun === description) return draft?.changed ?? null
  return { differed: true, hadText: !!draft.changed?.hadText || decisionParts(draft.begun).body !== "" }
}

export type AnswerStatus =
  | { kind: "saving" }
  | { kind: "unconfirmed" }
  | { kind: "refused"; reason: string }
  /** A newer answer than the one replaced is in effect; which one, the state of the owner says. */
  | { kind: "conflict" }

/** What is on the page when an answer is sent. */
export interface Sent {
  /** The chosen options that are offered now. */
  options: string[]
  /** The parts of the question. */
  shown: string[]
  description: string
  /** The hash of the lift list on the page. */
  lift?: string
}

function readDraft(slot: string): Draft | null {
  const key = partsOf(slot)?.[1]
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
  const lift = str(sent.lift_shown)
  const request =
    id && shown && replaces !== null
      ? { request_id: id, key, options: strings(sent.options), text: String(sent.text ?? ""), replaces, shown, ...(lift && { lift_shown: lift }) }
      : null
  const options = list(value.options).flatMap((entry): Option[] => {
    const { id, label, consequence } = raw(entry)
    return typeof id === "string" ? [{ id, label: String(label ?? ""), consequence: String(consequence ?? "") }] : []
  })
  return {
    options,
    text: String(value.text ?? ""),
    lift: str(value.lift) ?? undefined,
    base: num(value.base) ?? 0,
    request,
    unsure: value.unsure === true,
    description: String(value.description ?? ""),
    begun: typeof value.begun === "string" ? value.begun : null,
    changed: isRaw(value.changed) ? { differed: value.changed.differed === true, hadText: value.changed.hadText === true } : null,
  }
}

const load = () =>
  new Map(
    storedKeys(PREFIX).flatMap((stored): [string, Draft][] => {
      const slot = stored.slice(PREFIX.length)
      const draft = readDraft(slot)
      // A draft without a viewer is kept for nobody.
      if (!draft) dropStored(stored)
      return draft ? [[slot, draft]] : []
    }),
  )

interface Kept {
  drafts: Map<string, Draft>
  statuses: Map<string, AnswerStatus>
  /** Those with a request under way. */
  busy: Set<string>
}

/**
 * The answers being given, over all pages: a request goes on when its question is left. Drafts are
 * kept by the login that typed them; words and requests under way go with the number of the viewer.
 */
export function useAnswers(owner: Owner, learn: (key: string, question: Raw) => void) {
  const [kept, setKept] = useState<Kept>(() => ({ drafts: load(), statuses: new Map(), busy: new Set() }))
  const held = useRef(kept)
  const { read, canWrite, viewer } = owner
  const login = keptUnder(viewer)
  const slot = (key: string) => (login === null ? null : slotOf(login, key))
  const live = (key: string) => `${viewer.n} ${key}`

  const update = (change: (next: Kept) => void) => {
    const { drafts, statuses, busy } = held.current
    const next = { drafts: new Map(drafts), statuses: new Map(statuses), busy: new Set(busy) }
    change(next)
    held.current = next
    setKept(next)
  }
  const put = (own: string, draft: Draft | null) => {
    if (draft) writeStored(PREFIX + own, JSON.stringify(draft))
    else dropStored(PREFIX + own)
    update((next) => (draft ? next.drafts.set(own, draft) : next.drafts.delete(own)))
  }
  const mark = (now: string, status: AnswerStatus | null, busy = false) =>
    update((next) => {
      if (status) next.statuses.set(now, status)
      else next.statuses.delete(now)
      if (busy) next.busy.add(now)
      else next.busy.delete(now)
    })
  const draftOf = (key: string, drafts = held.current.drafts) => {
    const own = slot(key)
    return own === null ? undefined : drafts.get(own)
  }

  /** The row in effect cannot be read: the next "Save answer" names its number and so replaces it. */
  const replacesUnreadable = (key: string, draft: Draft, seq: number) => {
    put(slot(key)!, { ...draft, base: seq, request: null, unsure: false })
    mark(live(key), null)
  }
  // A draft aims at the row that the last reading cannot read, and such a reading ends an older conflict. A
  // request whose outcome is open, or that is under way, stays as it was sent.
  useEffect(() => {
    for (const [key, seq] of owner.state?.unreadable ?? []) {
      const draft = draftOf(key)
      if (!draft || draft.unsure || held.current.busy.has(live(key))) continue
      const conflict = held.current.statuses.get(live(key))?.kind === "conflict"
      if (conflict || (draft.request?.replaces ?? draft.base) !== seq) replacesUnreadable(key, draft, seq)
    }
  }, [owner.state, kept.drafts, kept.statuses])

  const send = async (key: string, page?: Sent) => {
    const own = slot(key)
    const now = live(key)
    const draft = draftOf(key)
    if (own === null || !draft || held.current.busy.has(now) || !(draft.request || page)) return
    const service = owner.service()
    mark(now, { kind: "saving" }, true)
    const request =
      draft.request ??
      {
        request_id: crypto.randomUUID(),
        key,
        options: page!.options,
        text: draft.text,
        replaces: draft.base,
        shown: await digest(page!.shown),
        ...(page!.lift && { lift_shown: page!.lift }),
      }
    if (!service.current()) return mark(now, null)
    const sent: Draft = { ...draft, request, unsure: true, description: draft.request ? draft.description : page!.description }
    put(own, sent)
    const outcome = await service.answer(request, { unsure: draft.unsure, onUnknown: () => mark(now, { kind: "unconfirmed" }, true) })
    // The draft may have changed, when its viewer left and came back meanwhile.
    if (held.current.drafts.get(own)?.request?.request_id !== request.request_id) return mark(now, null)
    if (outcome.kind === "saved") {
      const { login, at, seq, to, delivery, labels, way } = outcome
      const answer = { options: request.options, labels, text: request.text, login, at, seq, to, delivery, itemChanged: false, ...(way && { way }) }
      service.note((state) => noteAnswer(state, key, answer))
      put(own, null)
      mark(now, null)
      void read()
    } else if (outcome.kind === "conflict") {
      const held = outcome.inEffect
      if (held?.unreadable) {
        service.note((state) => noteUnreadable(state, key, held.seq))
        return replacesUnreadable(key, draft, held.seq)
      }
      if (held?.login && held.at && held.seq !== request.replaces) {
        const { login, at, seq, to, delivery, itemChanged } = held
        const value = raw(held.value)
        const newer = { options: strings(value.options), labels: strings(value.labels), text: String(value.text ?? ""), login, at, seq, to, delivery, itemChanged }
        service.note((state) => noteAnswer(state, key, newer))
        // After a 409 only a press sends the draft again, also after a reload.
        put(own, { ...sent, request: null, unsure: false })
        return mark(now, { kind: "conflict" })
      }
      put(own, { ...draft, base: held?.seq ?? draft.base, request: null, unsure: false })
      mark(now, { kind: "refused", reason: outcome.reason })
    } else if (outcome.kind === "changed") {
      if (!service.current()) return mark(now, null)
      learn(key, outcome.question)
      service.note((state) => noteChanged(state, key))
      // The reply shows that this login may write; a read that fails now says nothing against it.
      void read(true)
      const differs = (str(outcome.question.description) ?? "") !== sent.description
      // A later change adds to what earlier ones told and takes nothing away.
      const changed = {
        differed: differs || !!draft.changed?.differed,
        hadText: !!draft.changed?.hadText || (differs && decisionParts(sent.description).body !== ""),
      }
      // What was chosen may not mean the same now, so it is chosen anew.
      put(own, { ...sent, options: [], request: null, unsure: false, changed })
      mark(now, null)
    } else if (outcome.kind === "refused") {
      put(own, { ...sent, unsure: false })
      mark(now, { kind: "refused", reason: outcome.reason })
    } else {
      mark(now, { kind: "unconfirmed" })
    }
  }

  // After a reload, what was not confirmed is sent again, once.
  const repeated = useRef(false)
  useEffect(() => {
    if (!canWrite || repeated.current) return
    repeated.current = true
    for (const [own, draft] of held.current.drafts) {
      const key = partsOf(own)![1]
      if (own === slot(key) && draft.request) void send(key)
    }
  }, [canWrite])

  return {
    /** Takes in a question that the service sent in place of the page's. */
    learn,
    draft: (key: string) => draftOf(key, kept.drafts),
    status: (key: string) => kept.statuses.get(live(key)),
    busy: (key: string) => kept.busy.has(live(key)),
    /** A changed answer is a new request. */
    change: (key: string, options: Option[], text: string, description: string, lift?: string) => {
      const own = slot(key)
      if (own === null) return
      const old = draftOf(key)
      const base = old?.base ?? owner.state?.answers.get(key)?.seq ?? owner.state?.unreadable.get(key) ?? 0
      put(own, { options, text, lift, base, request: null, unsure: false, description: "", begun: old?.begun ?? description, changed: old?.changed ?? null })
      mark(live(key), null)
    },
    save: send,
    replace: (key: string, answer: Answer, page: Sent) => {
      const own = slot(key)
      const draft = draftOf(key)
      if (own === null || !draft) return
      put(own, { ...draft, base: answer.seq, request: null, unsure: false })
      void send(key, page)
    },
    keep: (key: string) => {
      const own = slot(key)
      if (own === null) return
      put(own, null)
      mark(live(key), null)
    },
  }
}

export type Answers = ReturnType<typeof useAnswers>
