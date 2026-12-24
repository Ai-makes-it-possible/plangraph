import { ArrowDown, ArrowUp, User } from "lucide-react"
import { useEffect, useState, type FormEvent } from "react"
import { Button } from "@/components/ui/button"
import { projectName, type GroupsFile } from "@/data/groups"
import { signOutAt } from "@/data/owner"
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
  const { login, profile, reader, testKey, signOut } = state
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
          {testKey && <p className="[overflow-wrap:anywhere]">Test login: it saves for {testKey} only, and nothing counts as the owner’s answer.</p>}
          {reader && <p>You can read: {reader.map((project) => projectName(groups, project)).join(", ")}.</p>}
          {signOut && (
            <a href={signOutAt(signOut, location.href)} className="flex h-10 items-center rounded-lg border px-3 font-medium hover:bg-muted">
              Change user
            </a>
          )}
          {keeps && <ProfileForm owner={owner} groups={groups} />}
        </div>
      )}
    </div>
  )
}

function ProfileForm({ owner, groups }: { owner: Owner; groups: GroupsFile }) {
  const state = owner.state!
  const { profile, reader } = state
  const [name, setName] = useState(profile?.name ?? "")
  const [colours, setColours] = useState<Colours>(profile?.colours ?? "system")
  const [order, setOrder] = useState(reader ? state.order.order : [])
  const [said, setSaid] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)

  const move = (at: number, by: number) => {
    const next = [...order]
    ;[next[at], next[at + by]] = [next[at + by]!, next[at]!]
    setOrder(next)
  }
  const save = async (event: FormEvent) => {
    event.preventDefault()
    const service = owner.service()
    setBusy(true)
    setSaid("Saving…")
    const outcome = await service.profile({ request_id: crypto.randomUUID(), name: name.trim(), colours, order, replaces: profile?.seq ?? 0 })
    if (!service.current()) return
    await owner.read(true)
    setBusy(false)
    if (outcome.kind === "saved") setSaid("Saved")
    else if (outcome.kind === "refused") setSaid(`Not saved: ${outcome.reason}`)
    else if (outcome.kind === "unknown") setSaid("Not confirmed yet")
    else setSaid("Not saved: the profile was changed meanwhile")
  }

  return (
    <form onSubmit={save} className="flex flex-col gap-2 border-t pt-3">
      <label className="flex flex-col gap-1 font-medium">
        Shown name
        <input value={name} maxLength={64} onChange={(event) => setName(event.target.value)} className={`${FIELD} font-normal`} />
      </label>
      <label className="flex flex-col gap-1 font-medium">
        Colours
        <select value={colours} onChange={(event) => setColours(event.target.value as Colours)} className={`${FIELD} font-normal`}>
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
      <Button type="submit" className="h-10" disabled={busy}>
        Save profile
      </Button>
      <p role="status" data-testid="profile-status" className="empty:hidden">
        {said}
      </p>
    </form>
  )
}
