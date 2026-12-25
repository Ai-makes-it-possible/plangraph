import { useEffect, useState } from "react"
import { loadFile, type Loaded } from "@/data/load"
import { readSettings, type Setting, type SettingsFile } from "@/data/settings"
import { duration, secondsSince } from "@/lib/format"
import { useNow } from "@/lib/useNow"
import { CLOSED, groupSettings, stateOf } from "@/model/settings"
import { Note } from "@/shell/Note"

/** Each opening of the page reads the file, so a later publication and a failed read are not kept. */
function useSettings() {
  const [file, setFile] = useState<Loaded<SettingsFile>>()
  useEffect(() => {
    void loadFile("./settings.json", readSettings).then(setFile)
  }, [])
  return file
}

/** Keep the page heading available while its data is loading or unavailable. */
export function SettingsPage() {
  return (
    <>
      <h1 className="sr-only">Settings</h1>
      <SettingsContent />
    </>
  )
}

/** Report the file status or display the filterable settings. */
function SettingsContent() {
  const file = useSettings()
  const now = useNow(60_000, file)
  const [query, setQuery] = useState("")
  const [onlyDiffers, setOnlyDiffers] = useState(false)

  if (!file) return <Note>Loading the settings…</Note>
  if (!file.ok) return <Note>{file.reason === "missing" ? "No data about settings yet." : "settings.json could not be read."}</Note>
  const { settings, faults, unreadable, generatedAt } = file.data
  const groups = groupSettings(settings, query, onlyDiffers)
  const differing = settings.filter((setting) => setting.inForce === "no").length
  const age = secondsSince(generatedAt, now)
  // A search shows what it finds, also in the groups that are closed at first.
  const narrowed = query.trim() !== "" || onlyDiffers

  return (
    <div className="mx-auto flex max-w-5xl flex-col gap-3 p-3 sm:p-4">
      <p className="text-xs text-muted-foreground">
        {age === null ? "Time of this data unknown." : `As of ${duration(age)} ago.`} This page changes nothing.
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
          Only what differs ({differing})
        </button>
      </div>
      {faults.map((fault) => (
        <p key={fault} className="text-sm text-warn [overflow-wrap:anywhere]">
          {fault}
        </p>
      ))}
      {unreadable > 0 && <p className="text-sm text-warn">{unreadable} entries of settings.json could not be read and are not shown.</p>}
      {!groups.length && <Note>{narrowed ? "No setting matches." : "No setting is listed."}</Note>}
      {groups.map((group) => (
        <details key={`${group.subject}:${narrowed}`} open={narrowed || !CLOSED.has(group.subject)} className="rounded-xl border bg-card">
          <summary className="flex min-h-10 cursor-pointer items-center px-3 text-sm font-bold">
            {group.subject} ({group.settings.length})
          </summary>
          <ul className="divide-y border-t">
            {group.settings.map((setting) => (
              <Row key={setting.id} setting={setting} now={now} />
            ))}
          </ul>
        </details>
      ))}
    </div>
  )
}

/** One setting with its value, state, scope and source. */
function Row({ setting, now }: { setting: Setting; now: number }) {
  const { name, value, file, line, hosts, projects, inForce } = setting
  return (
    <li data-testid="setting" className={`flex flex-col gap-0.5 px-3 py-2 text-sm [overflow-wrap:anywhere] ${inForce === "no" ? "border-l-4 border-l-warn" : ""}`}>
      <span className="font-medium">{name}</span>
      <span className="font-mono">{value ?? "not set"}</span>
      {setting.default !== null && <span className="text-xs text-muted-foreground">Default: {setting.default}</span>}
      <span className={inForce === "no" ? "font-semibold text-warn" : "text-muted-foreground"}>{stateOf(setting, now)}</span>
      <span className="text-xs text-muted-foreground">
        Computers: {hosts} · Projects: {projects} · {file}
        {line !== null && ` line ${line}`}
      </span>
    </li>
  )
}
