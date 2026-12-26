import { useEffect, useState } from "react"
import { loadFile, type Loaded } from "@/data/load"
import { readSettings, type Setting, type SettingsFile } from "@/data/settings"
import type { Owner } from "@/data/useOwner"
import { duration, secondsSince } from "@/lib/format"
import { useFormats } from "@/lib/locale"
import { useNow } from "@/lib/useNow"
import { CLOSED, groupSettings, stateOf } from "@/model/settings"
import { Note } from "@/shell/Note"
import { SettingEdit } from "./SettingEdit"
import { ProfileLanguage } from "./ProfileLanguage"

/** Each opening of the page reads the file, so a later publication and a failed read are not kept. */
function useSettings() {
  const [file, setFile] = useState<Loaded<SettingsFile>>()
  useEffect(() => {
    let current = true
    let pending = false
    const read = async () => {
      if (pending) return
      pending = true
      const fresh = await loadFile("./settings.json", readSettings)
      if (current) setFile(fresh)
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
  return file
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
  const file = useSettings()
  const { number } = useFormats()
  const now = useNow(60_000, file)
  const [query, setQuery] = useState("")
  const [onlyDiffers, setOnlyDiffers] = useState(false)

  if (!file) return <Note>Loading the settings…</Note>
  if (!file.ok) return <Note>{file.reason === "missing" ? "No data about settings yet." : "settings.json could not be read."}</Note>
  const { settings, faults, unreadable, generatedAt, changes, changesUnreadable } = file.data
  const groups = groupSettings(settings, query, onlyDiffers)
  const differing = settings.filter((setting) => setting.inForce === "no").length
  const age = secondsSince(generatedAt, now)
  // A search shows what it finds, also in the groups that are closed at first.
  const narrowed = query.trim() !== "" || onlyDiffers

  return (
    <div className="mx-auto flex max-w-5xl flex-col gap-3 p-3 sm:p-4">
      <p className="text-xs text-muted-foreground">
        {age === null ? "Time of this data unknown." : `As of ${duration(age)} ago.`}
      </p>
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
      {unreadable > 0 && <p className="text-sm text-warn">{unreadable} entries of settings.json could not be read and are not shown.</p>}
      {owner.state?.settingsUnreadable && <p className="text-sm text-warn">Saved edits could not be read.</p>}
      {changesUnreadable && <p className="text-sm text-warn">Pull request status could not be read.</p>}
      {!groups.length && <Note>{narrowed ? "No setting matches." : "No setting is listed."}</Note>}
      {groups.map((group) => (
        <details key={`${group.subject}:${narrowed}`} open={narrowed || !CLOSED.has(group.subject)} className="rounded-xl border bg-card">
          <summary className="flex min-h-10 cursor-pointer items-center px-3 text-sm font-bold">
            {group.subject} ({number(group.settings.length)})
          </summary>
          <ul className="divide-y border-t">
            {group.settings.map((setting) => {
              const bounds = owner.state?.editableSettings?.get(setting.id)
              return (
                <Row key={setting.id} setting={setting} now={now}>
                  {bounds && <SettingEdit setting={setting} bounds={bounds} wish={owner.state?.settings?.get(setting.id)} change={changes.get(setting.id)} owner={owner} />}
                </Row>
              )
            })}
          </ul>
        </details>
      ))}
    </div>
  )
}

/** One setting with its value, state, scope and source. */
function Row({ setting, now, children }: { setting: Setting; now: number; children: React.ReactNode }) {
  const { number } = useFormats()
  const { name, value, file, line, hosts, projects, inForce } = setting
  return (
    <li data-testid="setting" className={`flex flex-col gap-0.5 px-3 py-2 text-sm [overflow-wrap:anywhere] ${inForce === "no" ? "border-l-4 border-l-warn" : ""}`}>
      <span className="font-medium">{name}</span>
      <span className="font-mono">{value ?? "not set"}</span>
      {setting.default !== null && <span className="text-xs text-muted-foreground">Default: {setting.default}</span>}
      <span className={inForce === "no" ? "font-semibold text-warn" : "text-muted-foreground"}>{stateOf(setting, now)}</span>
      <span className="text-xs text-muted-foreground">
        Computers: {hosts} · Projects: {projects} · {file}
        {line !== null && ` line ${number(line)}`}
      </span>
      {children}
    </li>
  )
}
