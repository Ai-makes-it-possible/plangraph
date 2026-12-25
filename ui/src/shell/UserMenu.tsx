import { ArrowDown, ArrowUp, User } from "lucide-react"
import { useEffect, useState, type FormEvent } from "react"
import { Button } from "@/components/ui/button"
import { projectName, type GroupsFile } from "@/data/groups"
import { signOutAt, type OwnerState } from "@/data/owner"
import type { Owner } from "@/data/useOwner"
import { applyColours, type Colours } from "./theme"

const FIELD = "h-10 w-full rounded-lg border bg-card px-3 text-sm outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50"

/** Who is signed in, the way to change that, and this login's profile. Nothing is shown before the service has named the login. */
export function UserMenu({ owner, groups }: { owner: Owner; groups: GroupsFile }) {
  const state = owner.state
  const [open, setOpen] = useState(false)
  const colours = state?.profile?.colours ?? "system"
  useEffect(() => applyColours(colours), [colours])
  useEffect(() => {
    if (!open) return
    const onKey = (event: KeyboardEvent) => event.key === "Escape" && setOpen(false)
    addEventListener("keydown", onKey)
    return () => removeEventListener("keydown", onKey)
  }, [open])
  if (!state?.login) return null
  const { login, loginHeader, profile, reader, testKey, signOut } = state
  const name = profile?.name || login
  const keeps = reader !== undefined || (state.canWrite && !testKey)
  return (
    <div className="relative shrink-0">
      <Button variant="ghost" className="h-10 min-w-10 gap-1.5 px-2" aria-expanded={open} aria-label={`Signed in as ${name}`} onClick={() => setOpen(!open)}>
        <User className="size-4" aria-hidden />
        <span data-testid="user-name" className="max-w-32 truncate max-lg:hidden">
          {name}
        </span>
      </Button>
      {open && (
        <div data-testid="user-panel" className="absolute top-full right-0 z-50 mt-1 flex max-h-[75dvh] w-72 flex-col gap-3 overflow-auto rounded-lg border bg-card p-3 text-sm shadow-lg">
          <p className="[overflow-wrap:anywhere]">
            Signed in as <strong>{name}</strong>
            {name !== login && ` (${login})`}
          </p>
          {testKey && loginHeader && <p className="[overflow-wrap:anywhere]">Test login: it saves for {testKey} only, and nothing counts as the owner’s answer.</p>}
          {!loginHeader && (reader !== undefined || testKey) && <p>Saving is not set up yet</p>}
          {reader && <p>You can read: {reader.map((project) => projectName(groups, project)).join(", ")}.</p>}
          {signOut && (
            <a href={signOutAt(signOut, location.href)} className="flex h-10 items-center rounded-lg border px-3 font-medium hover:bg-muted">
              Change user
            </a>
          )}
          {keeps && (loginHeader ? <ProfileForm owner={owner} groups={groups} /> : <p>Profile not set up yet</p>)}
        </div>
      )}
    </div>
  )
}

/** The form as filled from what is saved; `replaces` stays the revision it was filled from. */
const filled = ({ profile, reader, order }: OwnerState) => ({
  name: profile?.name ?? "",
  colours: profile?.colours ?? "system",
  order: reader ? order.order : [],
  replaces: profile?.seq ?? 0,
})

/** Edits the profile of the current login, using only its current project grants. */
function ProfileForm({ owner, groups }: { owner: Owner; groups: GroupsFile }) {
  const { reader } = owner.state!
  const [draft, setDraft] = useState(() => filled(owner.state!))
  const { name, colours } = draft
  const change = (part: Partial<typeof draft>) => setDraft((old) => ({ ...old, ...part }))
  // A project can be taken back or given while the form is open.
  const order = reader ? [...draft.order.filter((p) => reader.includes(p)), ...reader.filter((p) => !draft.order.includes(p))] : []
  const [feedback, setFeedback] = useState<{ viewer: number; message: string; busy: boolean } | null>(null)
  const current = feedback?.viewer === owner.viewer.n ? feedback : null

  const move = (at: number, by: number) => {
    const next = [...order]
    ;[next[at], next[at + by]] = [next[at + by]!, next[at]!]
    change({ order: next })
  }
  /** Submits the draft and reports the reply only while its access is current. */
  const save = async (event: FormEvent) => {
    event.preventDefault()
    const service = owner.service()
    const viewer = owner.viewer.n
    setFeedback({ viewer, message: "Saving…", busy: true })
    const outcome = await service.profile({ request_id: crypto.randomUUID(), name: name.trim(), colours, order, replaces: draft.replaces })
    if (!service.current()) return
    const read = await owner.read(true)
    if (!service.current()) return
    // What was saved meanwhile is shown, so that the next save is made with it in view.
    if (outcome.kind === "conflict" && read) setDraft(filled(read))
    let message = "Not saved: the profile was changed meanwhile"
    if (outcome.kind === "saved") {
      change({ replaces: outcome.seq })
      message = "Saved"
    } else if (outcome.kind === "refused") message = `Not saved: ${outcome.reason}`
    else if (outcome.kind === "unknown") message = "Not confirmed yet"
    setFeedback({ viewer, message, busy: false })
  }

  return (
    <form onSubmit={save} className="flex flex-col gap-2 border-t pt-3">
      <label className="flex flex-col gap-1 font-medium">
        Shown name
        <input value={name} maxLength={64} onChange={(event) => change({ name: event.target.value })} className={`${FIELD} font-normal`} />
      </label>
      <label className="flex flex-col gap-1 font-medium">
        Colours
        <select value={colours} onChange={(event) => change({ colours: event.target.value as Colours })} className={`${FIELD} font-normal`}>
          <option value="system">As the system</option>
          <option value="light">Light</option>
          <option value="dark">Dark</option>
        </select>
      </label>
      {reader && order.length > 1 && (
        <fieldset className="flex flex-col gap-1">
          <legend className="font-medium">Order of the projects</legend>
          {order.map((project, at) => (
            <div key={project} data-testid="profile-project" className="flex items-center gap-1">
              <span className="min-w-0 flex-1 truncate">{projectName(groups, project)}</span>
              <Button type="button" variant="ghost" className="size-10" disabled={at === 0} aria-label={`Move ${projectName(groups, project)} up`} onClick={() => move(at, -1)}>
                <ArrowUp className="size-4" aria-hidden />
              </Button>
              <Button type="button" variant="ghost" className="size-10" disabled={at === order.length - 1} aria-label={`Move ${projectName(groups, project)} down`} onClick={() => move(at, 1)}>
                <ArrowDown className="size-4" aria-hidden />
              </Button>
            </div>
          ))}
        </fieldset>
      )}
      <p className="text-xs text-muted-foreground">The owner and the owner’s agents can read this profile. No reader sees another’s.</p>
      <Button type="submit" className="h-10" disabled={current?.busy}>
        Save profile
      </Button>
      <p role="status" data-testid="profile-status" className="empty:hidden">
        {current?.message}
      </p>
    </form>
  )
}
