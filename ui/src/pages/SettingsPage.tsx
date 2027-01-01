import { Info } from "lucide-react"
import { useEffect, useMemo, useState } from "react"
import { loadFile, type Loaded } from "@/data/load"
import { readSettings, type SettingsFile } from "@/data/settings"
import type { Owner } from "@/data/useOwner"
import { secondsSince } from "@/lib/format"
import { useFormats } from "@/lib/locale"
import { useNow } from "@/lib/useNow"
import { groupSettings, settingNames, settingSections } from "@/model/settings"
import { Note } from "@/shell/Note"
import { type SettingEditState } from "./SettingEdit"
import { SettingRow } from "./SettingRow"
import { PageTitle } from "@/shell/PageTitle"
import { usePageOptions } from "@/lib/usePageOptions"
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

const DIFFERS = "Differs"
const PROFILE = "Your profile"
const PLACES = "Places and limits"
const field = "h-10 min-w-0 max-w-full rounded-lg border bg-card px-3 text-sm focus-visible:outline-2 focus-visible:outline-ring"

/** Show one area at a time and preserve disclosures and edits while the publication refreshes. */
export function SettingsPage({ owner }: { owner: Owner }) {
  const state = useSettings()
  const file = state?.file
  const data = file?.ok ? file.data : null
  const { duration, number } = useFormats()
  const now = useNow(60_000, file)
  const [query, setQuery] = useState("")
  const [opened, setOpened] = useState<Record<string, boolean>>({})
  const [edits, setEdits] = useState<Record<string, SettingEditState>>({})
  const { options, setOptions } = usePageOptions()
  const canUseProfile = !!(owner.state?.loginHeader && owner.state.login && (owner.state.canWrite || owner.state.reader))
  const groups = useMemo(() => groupSettings(data?.settings ?? [], "", false), [data])
  const differing = data?.settings.filter((setting) => setting.inForce === "no").length ?? 0
  const areas = [
    { id: DIFFERS, label: `${DIFFERS} (${number(differing)})`, warnings: differing },
    ...groups.map(({ subject, settings }) => ({ id: subject, label: `${/^ai registry$/i.test(subject) ? "AI registry" : subject} (${number(settings.length)})`, warnings: settings.filter((setting) => setting.inForce === "no").length })),
    ...(canUseProfile ? [{ id: PROFILE, label: PROFILE, warnings: 0 }] : []),
  ]
  const [initialArea, setInitialArea] = useState<string>()
  useEffect(() => {
    if (data && initialArea === undefined) setInitialArea(differing ? DIFFERS : PLACES)
  }, [data, differing, initialArea])
  const selected = options.get("area") ?? initialArea ?? (differing ? DIFFERS : PLACES)
  const publishingOff = data?.faults.find((fault) => fault.startsWith("Settings publication is switched off."))
  const faults = data?.faults.filter((fault) => !fault.startsWith("Settings publication is switched off."))
  const area = areas.some(({ id }) => id === selected) ? selected : groups[0]?.subject ?? DIFFERS
  const searching = !!query.trim()
  const age = secondsSince(data?.generatedAt ?? null, now)
  const shown = searching || area === DIFFERS
    ? groupSettings(data?.settings ?? [], query, !searching)
    : groups.filter((group) => group.subject === area)
  const toggle = (key: string, open: boolean) => setOpened((prior) => ({ ...prior, [key]: open }))
  const select = (id: string) => { setQuery(""); setOptions({ area: id }) }

  return (
    <div className="mx-auto grid max-w-6xl gap-3 p-3 sm:p-4">
      <PageTitle controls={<div className="flex flex-wrap items-center gap-x-3 gap-y-1">
        {data && <p className="text-xs text-muted-foreground">{age === null ? "Time of this data unknown" : `As of ${duration(age)} ago`}</p>}
        <input type="search" aria-label="Search settings" placeholder="Search settings"
          value={query} onChange={(event) => setQuery(event.target.value)} className={`${field} w-full sm:w-auto`} />
      </div>}>Settings</PageTitle>
      {state?.stale && <p role="status" className="text-sm text-warn">Showing the last settings read.</p>}
      {faults?.map((fault) => <p key={fault} className="text-sm text-warn wrap-anywhere">{fault}</p>)}
      {!!data?.unreadable && <p className="text-sm text-warn">{number(data.unreadable)} entries of settings.json could not be read and are not shown.</p>}
      {owner.state?.settingsUnreadable && <p className="text-sm text-warn">Saved edits could not be read.</p>}
      {data?.changesUnreadable && <p className="text-sm text-warn">Pull request status could not be read.</p>}
      {!file && <Note>Loading the settings…</Note>}
      {file && !file.ok && <Note>{file.reason === "missing" ? "No data about settings yet." : "settings.json could not be read."}</Note>}
      {(data || canUseProfile) && (
        <div className="grid min-w-0 gap-3 md:grid-cols-[14rem_minmax(0,1fr)]">
          {!searching && <label className="grid gap-1 text-xs md:hidden">
            Area
            <select value={area} onChange={(event) => select(event.target.value)} className={field}>
              {areas.map(({ id, label, warnings }) => <option key={id} value={id} className={warnings ? "text-warn" : undefined}>{label}{warnings && id !== DIFFERS ? ` · ${number(warnings)} differ` : ""}</option>)}
            </select>
          </label>}
          <nav aria-label="Settings areas" className="hidden flex-col gap-1 md:flex">
            {areas.map(({ id, label, warnings }) => (
              <button key={id} type="button" aria-current={!searching && area === id ? "true" : undefined}
                onClick={() => select(id)} className="min-h-10 rounded-lg px-3 text-left text-sm hover:bg-muted focus-visible:outline-2 focus-visible:outline-ring aria-[current=true]:bg-muted aria-[current=true]:font-semibold">
                <span className={id === DIFFERS && warnings ? "text-warn" : undefined}>{label}</span>
                {id !== DIFFERS && warnings > 0 && <span className="ml-2 text-xs text-warn">{number(warnings)} differ</span>}
              </button>
            ))}
          </nav>
          <div className="grid min-w-0 content-start gap-3">
            {!searching && area === PROFILE ? <ProfileLanguage owner={owner} /> : (
              <>
                {!shown.length && data && <Note>{searching ? "No setting matches." : "No setting is listed."}</Note>}
                {publishingOff && <div className="flex items-center gap-1 text-xs text-muted-foreground">
                  <p>Settings cannot be changed on this page yet.</p>
                  <details className="relative">
                    <summary aria-label="About changing settings" className="flex size-10 cursor-pointer items-center justify-center rounded hover:bg-muted">
                      <Info className="size-4" aria-hidden />
                    </summary>
                    <p className="absolute right-0 z-10 w-56 rounded-lg border bg-card p-2 wrap-anywhere">{publishingOff}</p>
                  </details>
                </div>}
                {shown.map(({ subject, settings }) => {
                  const sections = settingSections(settings)
                  return (
                    <section key={subject} className="grid min-w-0 gap-2">
                      <h2 className="text-base font-semibold">{/^ai registry$/i.test(subject) ? "AI registry" : subject}</h2>
                      <p className="text-xs text-muted-foreground">{settings.some(({ registry }) => registry) ? "Reported" : "Running"} value known for {number(settings.filter(({ inForce, running }) => inForce !== "unknown" || running !== null).length)} of {number(settings.length)}</p>
                      {[...sections].map(([name, rows], i) => {
                        const key = JSON.stringify([searching ? "search" : area, subject, name])
                        const sectionOpen = opened[key] ?? (searching || sections.size <= 5 || i === 0)
                        const warnings = rows.filter((row) => row.inForce === "no").length
                        return (
                          <details key={key} className="min-w-0 rounded-xl border bg-card"
                            open={sectionOpen}
                            onToggle={(event) => {
                              const open = event.currentTarget.open
                              if (open !== sectionOpen) toggle(key, open)
                            }}>
                            <summary className="disclosure min-h-10 cursor-pointer px-3 py-2 text-sm font-medium focus-visible:outline-2 focus-visible:outline-ring">
                              {name} ({number(rows.length)}){warnings > 0 && <span className="ml-2 text-xs text-warn">{number(warnings)} differ</span>}
                            </summary>
                            {sectionOpen && <ul className="divide-y border-t">
                              {[...settingNames(rows)].map(([label, sameName]) => {
                                const render = (setting: typeof rows[number]) => <SettingRow key={setting.id} setting={setting} now={now} owner={owner}
                                  change={data?.changes.get(setting.id)} open={opened[setting.id] ?? false}
                                  toggle={(open) => toggle(setting.id, open)} edit={edits[setting.id]}
                                  update={(change) => setEdits((prior) => ({ ...prior, [setting.id]: { ...prior[setting.id], ...change } }))} />
                                if (sameName.length === 1) return render(sameName[0]!)
                                return <li key={label}>
                                  <details open={searching || area === DIFFERS || undefined}>
                                    <summary className="disclosure min-h-10 cursor-pointer px-3 py-2 text-sm">
                                      {label} ({number(sameName.length)})
                                    </summary>
                                    <ul className="divide-y border-t pl-3">{sameName.map(render)}</ul>
                                  </details>
                                </li>
                              })}
                            </ul>}
                          </details>
                        )
                      })}
                    </section>
                  )
                })}
              </>
            )}
          </div>
        </div>
      )}
    </div>
  )
}
