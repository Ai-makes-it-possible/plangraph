import { createContext, useContext } from "react"

/** The number of each project's colour. */
export const Colours = createContext<ReadonlyMap<string, number>>(new Map())

export const useColour = (project: string) => useContext(Colours).get(project)

/** The colour of a project as a square; whoever draws it writes the project's name beside it. */
export function ProjectMark({ project }: { project: string }) {
  const colour = useColour(project)
  if (colour === undefined) return null
  return <span aria-hidden data-testid="project-mark" data-of={project} data-project-colour={colour} className="project-mark" />
}
