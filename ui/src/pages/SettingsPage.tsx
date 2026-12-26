import { useEffect, useState } from "react"
import { loadFile, type Loaded } from "@/data/load"
import { readSettings, type Setting, type SettingsFile } from "@/data/settings"
import type { Owner } from "@/data/useOwner"
import { secondsSince } from "@/lib/format"
import { useFormats } from "@/lib/locale"
import { useNow } from "@/lib/useNow"
import { CLOSED, groupSettings, matchingSettings, stateOf } from "@/model/settings"
import { Note } from "@/shell/Note"
import { SettingEdit } from "./SettingEdit"
import { ProfileLanguage } from "./ProfileLanguage"

/** Read on entry and refresh in place, retaining the last readable file during an outage. */
function useSettings() {
  const [state, setState] = useState<{ file: Loaded<SettingsFile>; stale: boolean }>()
  useEffect(() => {
    let current = true
    let pending = false
    const read = async () => {
      if (pending) return
      pending = true
      const fresh = await loadFile("./settings.json", readSettings)
      if (current) setState((previous) => !fresh.ok && previous?.file.ok
        ? { file: previous.file, stale: true }
        : { file: fresh, stale: false })
      pending = false
    }
    void read()
    const timer = setInterval(() => void read(), 60_000)
    addEventListener("focus", read)
    return () => {
      current = false
      clearInterval(timer)
      removeEventListener("focus", read)
    }
  }, [])
  return state
}

/** Keep the page heading available while its data is loading or unavailable. */
export function SettingsPage({ owner }: { owner: Owner }) {
  return (
    <>
      <h1 className="sr-only">Settings</h1>
      <ProfileLanguage owner={owner} />
      <SettingsContent owner={owner} />
    </>
  )
}

/** Report the file status or display the filterable settings. */
function SettingsContent({ owner }: { owner: Owner }) {
  const state = useSettings()
  const file = state?.file
  const { duration, number } = useFormats()
  const now = useNow(60_000, file)
  const [query, setQuery] = useState("")
  const [onlyDiffers, setOnlyDiffers] = useState(false)

  if (!file) return <Note>Loading the settings…</Note>
  if (!file.ok) return <Note>{file.reason === "missing" ? "No data about settings yet." : "settings.json could not be read."}</Note>
  const { settings, faults, unreadable, generatedAt, changes, changesUnreadable } = file.data
  const groups = groupSettings(settings, "", false)
  const shown = new Set(matchingSettings(settings, query, onlyDiffers).map(({ id }) => id))
  const differing = settings.filter((setting) => setting.inForce === "no").length
  const age = secondsSince(generatedAt, now)
  // A search shows what it finds, also in the groups that are closed at first.
  const narrowed = query.trim() !== "" || onlyDiffers

  return (
    <div className="mx-auto flex max-w-5xl flex-col gap-3 p-3 sm:p-4">
      <p className="text-xs text-muted-foreground">
        {age === null ? "Time of this data unknown." : `As of ${duration(age)} ago.`}
      </p>
      {state?.stale && <p role="status" className="text-sm text-warn">Showing the last settings read.</p>}
      <div className="flex flex-wrap gap-2">
        <input
          type="search"
          aria-label="Search settings"
          placeholder="Search settings"
          value={query}
          onChange={(event) => setQuery(event.target.value)}
          className="h-10 min-w-0 flex-1 rounded-lg border bg-card px-3 text-sm outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50"
        />
        <button
          type="button"
          aria-pressed={onlyDiffers}
          onClick={() => setOnlyDiffers(!onlyDiffers)}
          className="h-10 rounded-lg border px-3 text-sm outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50 aria-pressed:bg-primary aria-pressed:text-primary-foreground"
        >
          Only what differs ({number(differing)})
        </button>
      </div>
      {faults.map((fault) => (
        <p key={fault} className="text-sm text-warn [overflow-wrap:anywhere]">
          {fault}
        </p>
      ))}
      {unreadable > 0 && <p className="text-sm text-warn">{number(unreadable)} entries of settings.json could not be read and are not shown.</p>}
      {owner.state?.settingsUnreadable && <p className="text-sm text-warn">Saved edits could not be read.</p>}
      {changesUnreadable && <p className="text-sm text-warn">Pull request status could not be read.</p>}
      {!shown.size && <Note>{narrowed ? "No setting matches." : "No setting is listed."}</Note>}
      {groups.map((group) => {
        const count = group.settings.filter(({ id }) => shown.has(id)).length
        return (
          <details key={group.subject} hidden={count === 0} open={narrowed || !CLOSED.has(group.subject)} className="rounded-xl border bg-card">
            <summary className="flex min-h-10 cursor-pointer items-center px-3 text-sm font-bold">
              {group.subject} ({number(count)})
            </summary>
            <ul className="divide-y border-t">
              {group.settings.map((setting) => {
                const bounds = owner.state?.editableSettings?.get(setting.id)
                return (
                  <Row key={setting.id} setting={setting} now={now} shown={shown.has(setting.id)}>
                    {owner.state?.canWrite && !setting.hidden && (
                      <SettingEdit setting={setting} bounds={bounds} wish={owner.state?.settings?.get(setting.id)}
                        change={changes.get(setting.id)} owner={owner} />
                    )}
                  </Row>
                )
              })}
            </ul>
          </details>
        )
      })}
    </div>
  )
}

/** One setting with its value, state, scope and source. */
function Row({ setting, now, shown, children }: { setting: Setting; now: number; shown: boolean; children: React.ReactNode }) {
  const { duration, number } = useFormats()
  const { name, value, file, line, hosts, projects, inForce } = setting
  return (
    <li data-testid="setting" className={`${shown ? "flex" : "hidden"} flex-col gap-0.5 px-3 py-2 text-sm [overflow-wrap:anywhere] ${inForce === "no" ? "border-l-4 border-l-warn" : ""}`}>
      <span className="font-medium">{name}</span>
      <span className="font-mono">{value ?? "not set"}</span>
      {setting.default !== null && <span className="text-xs text-muted-foreground">Default: {setting.default}</span>}
      <span className={inForce === "no" ? "font-semibold text-warn" : "text-muted-foreground"}>{stateOf(setting, now, duration)}</span>
      <span className="text-xs text-muted-foreground">
        Computers: {hosts} · Projects: {projects} · {file}
        {line !== null && ` line ${number(line)}`}
      </span>
      {children}
    </li>
  )
}
