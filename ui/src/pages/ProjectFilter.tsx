import { projectName, type GroupsFile } from "@/data/groups"
import { useFormats } from "@/lib/locale"
import { ProjectMark, useColour } from "./ProjectMark"

interface Props {
  /** The projects to choose from, each with its number. */
  counts: Map<string, number>
  groups: GroupsFile
  chosen: string | null
  choose: (project: string | null) => void
}

/** One button per project in its colour; a press on the chosen one shows all again. */
export function ProjectFilter({ counts, groups, chosen, choose }: Props) {
  const listed = [...counts].map(([project, count]) => ({ project, count, name: projectName(groups, project) })).sort((a, b) => a.name.localeCompare(b.name))
  if (!listed.length) return null
  return (
    <div role="group" aria-label="Project" className="flex flex-wrap gap-2">
      {listed.map((each) => (
        <Chip key={each.project} {...each} pressed={chosen === each.project} press={() => choose(chosen === each.project ? null : each.project)} />
      ))}
    </div>
  )
}

function Chip({ project, name, count, pressed, press }: { project: string; name: string; count: number; pressed: boolean; press: () => void }) {
  const { number } = useFormats()
  return (
    <button
      type="button"
      aria-pressed={pressed}
      onClick={press}
      data-project-colour={useColour(project)}
      className="project-chip flex min-h-10 min-w-10 cursor-pointer items-center gap-1.5 rounded-full px-3 text-sm outline-none [overflow-wrap:anywhere] focus-visible:ring-[3px] focus-visible:ring-ring"
    >
      <ProjectMark project={project} />
      <span>{name}</span>
      <span className="font-semibold tabular-nums">{number(count)}</span>
    </button>
  )
}
