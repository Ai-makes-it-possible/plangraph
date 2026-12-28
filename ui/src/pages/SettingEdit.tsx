import { type FormEvent } from "react"
import type { EditBounds, Setting, SettingChange, SettingWish } from "@/data/settings"
import type { SettingRequest } from "@/data/send"
import type { Owner } from "@/data/useOwner"
import { wishState } from "@/model/settings"

export interface SettingEditState {
  draft?: string
  saved?: SettingWish
  pending?: SettingRequest
  busy?: boolean
  notice?: string
}

const button = "min-h-10 min-w-10 rounded-lg border px-3 text-sm disabled:opacity-50"

/** Save or undo an edit with the revision displayed to the owner. */
export function SettingEdit({ setting, bounds, wish, change, owner, edit, update }: {
  setting: Setting
  bounds?: EditBounds
  wish?: SettingWish
  change?: SettingChange
  owner: Owner
  edit?: SettingEditState
  update: (change: Partial<SettingEditState>) => void
}) {
  const { draft = "", saved, pending, busy = false, notice = "" } = edit ?? {}
  const current = (saved?.seq ?? 0) > (wish?.seq ?? 0) ? saved : wish
  const publication = change?.seq === current?.seq ? change : undefined
  const before = setting.value !== null && /^\d+$/.test(setting.value) ? Number(setting.value) : null
  const wanted = /^\d+$/.test(draft) ? Number(draft) : null
  const admitted = owner.canWrite && owner.state?.loginHeader === true && !setting.hidden
  const editable = admitted && bounds !== undefined && !owner.state?.settingsUnreadable
  const send = async (request: SettingRequest) => {
    const service = owner.service()
    update({ busy: true })
    update({ notice: "" })
    const answer = await service.setting(request, { unsure: pending !== undefined })
    if (!service.current()) return
    update({ busy: false })
    if (answer.kind === "unknown") {
      update({ pending: request })
      update({ notice: "Unknown: the service has not confirmed the edit." })
      return
    }
    update({ pending: undefined })
    if (answer.kind === "saved") {
      update({ saved: { seq: answer.seq, value: request.value, at: answer.at, unreadable: false } })
      update({ draft: "" })
    } else if (answer.kind === "refused" || answer.kind === "conflict") {
      update({ notice: `Refused: ${answer.reason}` })
      if (answer.kind === "conflict" && answer.inEffect) update({ saved: {
        seq: answer.inEffect.seq, value: typeof answer.inEffect.value === "number" ? answer.inEffect.value : null,
        at: answer.inEffect.at, unreadable: answer.inEffect.unreadable,
      } })
    }
    void owner.read(true)
  }

  /** A new user action gets its own ID. An unknown outcome repeats the original request. */
  const request = (value: number | null) => send({
    request_id: crypto.randomUUID(), key: setting.id, value, before, replaces: current?.seq ?? 0,
  })
  const submit = (event: FormEvent) => {
    event.preventDefault()
    if (editable && !busy && !pending && wanted !== null && before !== null && wanted !== before) void request(wanted)
  }
  if (!bounds && !pending && !notice && !current) return null
  return (
    <div className="mt-1 flex flex-col gap-2">
      {current && (
        <div role="status">
          {wishState(setting, current, publication)}
          {publication?.link && <a href={publication.link} className="ml-2 inline-flex min-h-10 items-center underline">Pull request</a>}
        </div>
      )}
      {admitted && (bounds || pending) && (
        <form onSubmit={submit} className="flex flex-wrap items-center gap-2">
          {bounds && <input
            type="number" min={bounds.min} max={bounds.max} step="1" required
            className="min-h-10 w-32 max-w-full min-w-0 rounded-lg border bg-card px-2"
            aria-label={`New value for ${setting.name}`}
            value={draft} onChange={(event) => update({ draft: event.target.value })}
            disabled={!editable || busy || pending !== undefined || before === null}
          />}
          {bounds && <button type="submit" className={button} disabled={!editable || busy || pending !== undefined || before === null || wanted === null || wanted === before}>Save edit</button>}
          {bounds && current && current.value !== null && !current.unreadable && (
            <button type="button" className={button} disabled={!editable || busy || pending !== undefined} onClick={() => void request(null)}>Undo edit</button>
          )}
          {pending && <button type="button" className={button} disabled={busy} onClick={() => void send(pending)}>Retry edit</button>}
        </form>
      )}
      {notice && <p role="status" className="text-warn">{notice}</p>}
    </div>
  )
}
