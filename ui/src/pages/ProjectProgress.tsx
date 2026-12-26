import { useEffect, useState } from "react"
import { list, need, num, raw, str, strings } from "@/data/check"
import { loadFile, type Loaded } from "@/data/load"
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
export function ProjectProgress() {
  const { time } = useFormats()
  const [file, setFile] = useState<Loaded<ReturnType<typeof readProgress>>>()
  useEffect(() => {
    void loadFile("./project-progress.json", readProgress).then(setFile)
  }, [])
  if (!file || (!file.ok && file.reason === "missing")) return null
  if (!file.ok) return <p className="text-xs text-muted-foreground">Project progress could not be read.</p>
  const { findings, unread } = file.data
  if (findings.length === 0 && unread.length === 0) return null
  return (
    <section aria-label="Project progress" className="min-w-0 rounded-xl border bg-card px-3 py-2 text-sm [overflow-wrap:anywhere]">
      <ul className="space-y-1">
        {findings.map(({ project, cause, at }) => (
          <li key={project} data-finding="no_progress">
            <strong>{project}</strong> · {cause}. Idle since <time dateTime={at}>{time(at)}</time>.
          </li>
        ))}
        {unread.map((source) => <li key={source}>{source} could not be read.</li>)}
      </ul>
    </section>
  )
}
