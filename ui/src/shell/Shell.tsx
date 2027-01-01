import { Activity, ChartNoAxesCombined, CircleHelp, ClipboardList, FolderKanban, GitPullRequest, Settings } from "lucide-react"
import { Fragment, useId, type ReactNode } from "react"
import { useFormats } from "@/lib/locale"
import { hrefOf, type Route } from "@/lib/route"
import { ProjectMark } from "@/pages/ProjectMark"
import { Stamp } from "./Stamp"

export interface Crumb {
  label: string
  /** Shown small behind a plain title. */
  key?: string
  tooltip?: string
  /** The project this part names, for its colour. */
  project?: string
  /** The last part of the path has none. */
  route?: Route
}

const PAGES = [
  { label: "Projects", route: { page: "projects" }, icon: FolderKanban },
  { label: "Questions", route: { page: "questions", key: null }, icon: CircleHelp },
  { label: "Decisions", route: { page: "decisions", id: null }, icon: ClipboardList },
  { label: "Now", route: { page: "now" }, icon: Activity },
  { label: "Pull requests", route: { page: "pulls" }, icon: GitPullRequest },
  { label: "Telemetry", route: { page: "telemetry" }, icon: ChartNoAxesCombined },
  { label: "Settings", route: { page: "settings" }, icon: Settings },
] as const

interface LinksProps {
  current: Route["page"]
  /** The questions that wait for an answer; null while not known. */
  waiting: number | null
  className: string
  link: string
}

/** Keep page links on the same row, using accessible icon links at tablet widths. */
function PageLinks({ current, waiting, className, link }: LinksProps) {
  const { number } = useFormats()
  const active = current === "project" || current === "item" ? "projects" : current
  return (
    <nav aria-label="Pages" className={className}>
      {PAGES.map(({ label, route, icon: Icon }) => (
        <a
          key={label}
          href={hrefOf(route)}
          title={label}
          aria-current={active === route.page ? "page" : undefined}
          className={`${link} rounded-lg font-medium text-muted-foreground outline-none hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/50 aria-[current=page]:bg-muted aria-[current=page]:text-foreground`}
        >
          <Icon className="size-4 shrink-0 max-sm:size-5" aria-hidden />
          <span className="sm:max-xl:sr-only">{label}</span>
          {route.page === "questions" && waiting !== null && (
            <span
              data-testid="question-count"
              className="rounded-full bg-primary px-1.5 text-[11px] leading-4 font-semibold text-primary-foreground max-sm:absolute max-sm:top-1 max-sm:left-1/2 max-sm:ml-2"
            >
              {number(waiting)}
            </span>
          )}
        </a>
      ))}
    </nav>
  )
}

/** Fit a crumb's label and optional key side by side. */
function CrumbText({ crumb }: { crumb: Crumb }) {
  return (
    <>
      {crumb.project && (
        <span className="mr-1.5 flex shrink-0">
          <ProjectMark project={crumb.project} />
        </span>
      )}
      <span className="truncate">{crumb.label}</span>
      {crumb.key && <span className="ml-1.5 max-w-1/2 shrink-0 truncate font-mono text-xs font-normal text-muted-foreground">{crumb.key}</span>}
    </>
  )
}

/** Frame the active page without taking graph space for additional stamp information. */
export function Shell({
  route,
  waiting,
  path,
  pathControls,
  generated,
  keeperReadAt,
  headSeq,
  search,
  user,
  children,
}: {
  route: Route
  waiting: number | null
  path: Crumb[]
  pathControls?: ReactNode
  generated: string | null
  keeperReadAt: string | null
  headSeq: number | null
  search: ReactNode
  user?: ReactNode
  children: ReactNode
}) {
  const fullCrumbId = useId()
  const current = path.at(-1)
  const Current = route.page === "project" || route.page === "item" ? "h1" : "span"
  return (
    <div className="flex h-dvh flex-col">
      <header className="flex items-center gap-2 border-b bg-card px-3 py-2 sm:gap-3 sm:px-4">
        <PageLinks current={route.page} waiting={waiting} className="flex gap-1 max-sm:hidden" link="flex h-10 min-w-10 items-center justify-center gap-1.5 whitespace-nowrap px-2 text-sm xl:px-3" />
        {search}
        <Stamp keeperReadAt={keeperReadAt} generated={generated} headSeq={headSeq} />
        {user}
      </header>
      {path.length > 0 && <nav aria-label="Path" data-testid="path" className="flex min-w-0 items-center gap-1 overflow-hidden border-b px-3 text-sm sm:px-4">
        {path.map((crumb, i) => (
          <Fragment key={i}>
            {i > 0 && <span className="text-muted-foreground" aria-hidden>›</span>}
            {crumb.route ? (
              <a
                href={hrefOf(crumb.route)}
                title={crumb.tooltip ?? crumb.label}
                className="flex h-10 max-w-80 min-w-10 shrink items-center rounded-md px-1 text-muted-foreground outline-none hover:text-foreground hover:underline focus-visible:ring-[3px] focus-visible:ring-ring/50"
              >
                <CrumbText crumb={crumb} />
              </a>
            ) : (
              <Current aria-current="location" className={`flex min-w-10 max-w-[55%] font-semibold ${Current === "h1" ? "text-xl" : ""}`}>
                <button type="button" popoverTarget={fullCrumbId} title={crumb.tooltip ?? crumb.label}
                  className="flex h-10 w-full min-w-0 cursor-pointer items-center rounded-md px-1 hover:underline focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring">
                  <CrumbText crumb={crumb} />
                </button>
              </Current>
            )}
          </Fragment>
        ))}
        {pathControls}
      </nav>}
      {current && (
        <div key={current.label} id={fullCrumbId} popover="auto" data-full-title=""
          className="m-auto max-h-[80dvh] max-w-[90vw] overflow-auto rounded-lg border bg-card p-3 text-sm shadow-lg wrap-anywhere">
          <span>{current.tooltip ?? current.label}</span>{current.key && <span className="ml-1.5 font-mono">{current.key}</span>}
        </div>
      )}
      <main className="relative min-h-0 flex-1 overflow-auto">{children}</main>
      <PageLinks
        current={route.page}
        waiting={waiting}
        className="grid grid-cols-7 gap-0.5 border-t bg-card px-1 py-1 sm:hidden"
        link="relative flex h-12 flex-col items-center justify-center gap-0.5 text-center text-[11px] leading-tight"
      />
    </div>
  )
}
