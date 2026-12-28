import { useEffect, useState } from "react"
import { list, need, num, raw, str, strings } from "@/data/check"
import { loadFile, type Loaded } from "@/data/load"
import { projectName, type GroupsFile } from "@/data/groups"
import { secondsSince } from "@/lib/format"
import { ProjectMark } from "./ProjectMark"
import { useFormats } from "@/lib/locale"

/** The release projection, after the server has chosen the file of this login. */
function readProgress(value: unknown) {
  const file = need(value, "findings")
  const findings = list(file.findings).map((entry) => {
    const { project, cause, since } = raw(entry)
    const time = new Date((num(since) ?? Number.NaN) * 1000)
    if (!str(project) || !str(cause) || !Number.isFinite(time.getTime())) throw new Error("bad project finding")
    return { project: str(project)!, cause: str(cause)!, at: time.toISOString() }
  })
  const unread = list(file.unread).map((entry) => {
    const { source, project } = raw(entry)
    if (!str(source) || !str(project)) throw new Error("bad project source")
    return `${source} for ${project}`
  })
  return { findings, unread: [...strings(file.sources), ...unread] }
}

/** Project standstills stay with the Now page and the current login. */
export function ProjectProgress({ groups, now }: { groups: GroupsFile; now: number }) {
  const { time, number, duration } = useFormats()
  const [file, setFile] = useState<Loaded<ReturnType<typeof readProgress>>>()
  useEffect(() => {
    void loadFile("./project-progress.json", readProgress).then(setFile)
  }, [])
  if (!file || (!file.ok && file.reason === "missing")) return null
  if (!file.ok) return <p className="text-xs text-muted-foreground">Project progress could not be read.</p>
  const { findings, unread } = file.data
  if (findings.length === 0 && unread.length === 0) return null
  return (
    <section aria-label="Project progress" className="flex min-w-0 flex-wrap items-start gap-2 text-sm wrap-anywhere">
      {findings.map(({ project, cause, at }) => {
        const seconds = secondsSince(at, now)
        const idle = seconds === null ? "idle" : seconds >= 3600 && seconds < 48 * 3600
          ? `idle ${number(Math.floor(seconds / 3600))} h` : `idle ${duration(seconds)}`
        return (
          <details key={project} data-finding="no_progress" className="min-w-0 max-w-full rounded-xl border bg-card">
            <summary className="disclosure min-h-10 cursor-pointer list-none flex-wrap items-center gap-2 px-3 text-sm focus-visible:outline-2 focus-visible:outline-ring">
              <ProjectMark project={project} /><strong>{projectName(groups, project)}</strong>
              <span className="text-xs text-warn">{idle}</span>
            </summary>
            <p className="border-t px-3 py-2 text-xs">{cause}. Idle since <time dateTime={at}>{time(at)}</time>.</p>
          </details>
        )
      })}
      {unread.length > 0 && (
        <details className="min-w-0 max-w-full rounded-xl border bg-card">
          <summary className="disclosure min-h-10 cursor-pointer px-3 py-2 text-sm text-warn focus-visible:outline-2 focus-visible:outline-ring">
            {number(unread.length)} {unread.length === 1 ? "source" : "sources"} could not be read
          </summary>
          <ul className="grid gap-1 border-t px-3 py-2 text-xs">
            {unread.map((source, index) => <li key={index}>{source} could not be read.</li>)}
          </ul>
        </details>
      )}
    </section>
  )
}
