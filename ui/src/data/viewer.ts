/**
 * Who is logged in, in one place. What is read, typed, sent or retried belongs to the number of one
 * viewer. A state for another login or access scope ends it, and so does a 401 or 403 of
 * any request: nothing that was held or is under way for it goes on.
 */
import { list, str } from "./check"
import { loadHistory, merge, type OwnerState } from "./owner"
import { saveAnswer, saveLater, saveMore, saveOrder, saveProfile, saveSetting, undoOrder, type AnswerRequest, type LaterRequest, type MoreRequest, type OrderRequest, type ProfileRequest, type Sending, type SettingRequest, type UndoRequest } from "./send"

export interface Viewer {
  /** Rises with each change. */
  n: number
  /** Null until a state was read, and once the login is not admitted. */
  login: string | null
  canWrite: boolean
}

/** The login under which the tab keeps what is typed and pending; null where nothing may be typed. */
export const keptUnder = (viewer: Viewer) => (viewer.canWrite ? viewer.login : null)

export const slotOf = (login: string, key: string) => JSON.stringify([login, key])

/** The login and the item of a stored slot; null for a name that has no login. */
export function partsOf(slot: string): [login: string, key: string] | null {
  try {
    const [login, key] = list(JSON.parse(slot))
    const parts = [str(login), str(key)] as const
    return parts[0] && parts[1] ? [parts[0], parts[1]] : null
  } catch {
    return null
  }
}

/** A reader's grant is a set, and an empty grant still admits the reader profile. */
function sameProjects(held: string[] | undefined, read: string[] | undefined): boolean {
  if (!held || !read) return held === read
  const before = new Set(held)
  const after = new Set(read)
  return before.size === after.size && read.every((project) => before.has(project))
}

export class Session {
  viewer: Viewer = { n: 0, login: null, canWrite: false }
  /** What was read for the present viewer. */
  state: OwnerState | null = null
  private over = new AbortController()
  private get: Sending["get"]

  constructor(get?: Sending["get"]) {
    this.get = get
  }

  /** Takes in a state that was read, ending the viewer when its access changed. */
  read(state: OwnerState) {
    const same = this.state && state.login === this.viewer.login && state.canWrite === this.viewer.canWrite
      && sameProjects(this.state.reader, state.reader)
    if (!same) this.turn(state.login, state.canWrite)
    this.state = same ? merge(this.state, state) : state
  }

  /** Ends viewer `n` as a login that is not admitted; false when it is not the present one. */
  end(n: number) {
    if (n !== this.viewer.n || !this.state) return false
    this.turn(null, false)
    this.state = null
    return true
  }

  /** What the present viewer sends and takes in with; `ended` is told when a reply ends it. */
  service(ended?: (refresh: boolean) => void) {
    const { n, login } = this.viewer
    const { signal } = this.over
    const onShut = (refresh = true) => {
      if (this.end(n)) ended?.(refresh)
    }
    const sending = (given: Sending): Sending => ({ get: this.get, ...given, login, signal, onShut })
    return {
      current: () => n === this.viewer.n,
      /** Only the viewer that started a refused history read can be ended by it. */
      history: async () => {
        const found = await loadHistory(this.get)
        if (found === "refused") onShut(false)
        return found
      },
      answer: (request: AnswerRequest, given: Sending = {}) => saveAnswer(request, sending(given)),
      later: (request: LaterRequest, given: Sending = {}) => saveLater(request, sending(given)),
      more: (request: MoreRequest, given: Sending = {}) => saveMore(request, sending(given)),
      order: (request: OrderRequest, given: Sending = {}) => saveOrder(request, sending(given)),
      undo: (request: UndoRequest, given: Sending = {}) => undoOrder(request, sending(given)),
      profile: (request: ProfileRequest, given: Sending = {}) => saveProfile(request, sending(given)),
      setting: (request: SettingRequest, given: Sending = {}) => saveSetting(request, sending(given)),
      /** Takes in what the service has confirmed, ahead of the next read. */
      note: (change: (state: OwnerState) => OwnerState) => {
        if (n === this.viewer.n && this.state) this.state = change(this.state)
      },
    }
  }

  private turn(login: string | null, canWrite: boolean) {
    this.over.abort()
    this.over = new AbortController()
    this.viewer = { n: this.viewer.n + 1, login, canWrite }
  }
}
