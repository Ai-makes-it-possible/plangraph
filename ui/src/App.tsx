import { Button } from "@/components/ui/button"
import { PageTitle } from "@/shell/PageTitle"
import { wishesByProject, type WishRow } from "@/model/wishes"
import { useEffect, useMemo, useRef, useState, type RefObject } from "react"
import { noGroups, phaseKey, projectName, resolvePhase, type GroupsFile } from "@/data/groups"
import type { Failure, Loaded } from "@/data/load"
import type { Item, PlanFile } from "@/data/plan"
import { chosenWords, reminding, savedKeys } from "@/data/owner"
import { UNREADABLE } from "@/lib/format"
import { formats, Locale, supportedLocale } from "@/lib/locale"
import { useData, type Data } from "@/data/useData"
import { useNewerQuestions } from "@/data/useNewerQuestions"
import { useAnswers, type Answers } from "@/data/useAnswers"
import { useOwner, type Owner } from "@/data/useOwner"
import { hrefOf, navigate, parseHash, projectRoute, redirect, useHash, type Route } from "@/lib/route"
import { useNow } from "@/lib/useNow"
import { projectColours } from "@/model/colours"
import { indexItems } from "@/model/details"
import { jumpTo } from "@/model/jump"
import { phaseBox } from "@/model/scene"
import { projectOrder } from "@/model/order"
import { describeQuestion, questionsOf, reminders, sections, type Question } from "@/model/questions"
import { ofProject, OTHER, OTHER_NAME, phaseLabel, phaseTitle, placeOf, plainTitle } from "@/model/tree"
import { ALL_PAST, type PastView } from "@/pages/pastView"
import { Colours } from "@/pages/ProjectMark"
import type { QuestionsView } from "@/pages/QuestionsPage"
import type { WishesExit } from "@/pages/useProjectPanelFocus"
import { lazyPage } from "@/shell/lazyPage"
import { Note } from "@/shell/Note"
import { Search } from "@/shell/Search"
import { Shell, type Crumb } from "@/shell/Shell"
import { UserMenu } from "@/shell/UserMenu"

// Each page loads its own script, so that the browser loads only what the opened page needs.
const DecisionsPage = lazyPage(() => import("@/pages/DecisionsPage").then((m) => m.DecisionsPage))
const HistoryPage = lazyPage(() => import("@/pages/HistoryPage").then((m) => m.HistoryPage))
const NowPage = lazyPage(() => import("@/pages/NowPage").then((m) => m.NowPage))
const ProjectList = lazyPage(() => import("@/pages/ProjectList").then((m) => m.ProjectList))
const ProjectPage = lazyPage(() => import("@/pages/ProjectPage").then((m) => m.ProjectPage))
const PullsPage = lazyPage(() => import("@/pages/PullsPage").then((m) => m.PullsPage))
const QuestionsPage = lazyPage(() => import("@/pages/QuestionsPage").then((m) => m.QuestionsPage))
const QuestionView = lazyPage(() => import("@/pages/QuestionView").then((m) => m.QuestionView))
const TelemetryPage = lazyPage(() => import("@/pages/TelemetryPage").then((m) => m.TelemetryPage))
const SettingsPage = lazyPage(() => import("@/pages/SettingsPage").then((m) => m.SettingsPage))

/** The current page or its breadcrumb trail, with links to parent views. */
function pathOf(route: Route, groups: GroupsFile, items: Item[]): Crumb[] {
  if (route.page === "decisions") return route.id === null
    ? []
    : [{ label: "Decisions", route: { ...route, id: null } }, { label: route.id }]
  if (route.page === "questions") {
    if (route.key === null && route.history) return [{ label: "Questions", route: { page: "questions", key: null } }, { label: "History" }]
    if (route.key === null) return []
    return [{ label: "Questions", route: { page: "questions", key: null } }, { label: route.key.slice(route.key.indexOf(":") + 1) }]
  }
  if (route.page !== "project" && route.page !== "item") return []
  if (route.page === "item") return [{ label: route.key }]
  const path: Crumb[] = [{ label: "Projects", route: { page: "projects" } }]
  if (route.page === "project") {
    const { project, phase, item } = route
    path.push({ label: projectName(groups, project), project, route: projectRoute(project) })
    const stands = phase !== null ? (groups.phases.get(phaseKey(project, phase)) ?? OTHER) : route.open.length === 1 ? route.open[0]! : null
    const group = stands === null ? null : (ofProject(projectRoute(project, { open: [stands] }), items, groups).open[0] ?? null)
    // What no group holds is one list: it has no phase of its own to name.
    if (group === OTHER) {
      path.push({ label: OTHER_NAME, route: projectRoute(project, { open: [OTHER] }) })
    } else if (group !== null) {
      const label = groups.groups.find((g) => g.id === group)?.name ?? OTHER_NAME
      path.push({ label, route: projectRoute(project, { open: [group] }) })
    }
    if (phase !== null && stands !== OTHER) {
      const { title, full } = phaseTitle(groups, project, phase, items.find((i) => i.project === project && i.id === phase)?.title)
      const label = phaseLabel(phase)
      const names = title ? { label: title, key: label, tooltip: full ?? title } : { label }
      path.push({ ...names, route: projectRoute(project, { open: group === null ? [] : [group], phase }) })
    }
    if (item !== null) path.push({ label: item })
  }
  delete path.at(-1)!.route
  return path
}

const NO_ITEMS: Item[] = []

/** The address names an item: phase and group are where the item stands now, not what the address said. */
function follow(route: Route, items: Item[], groups: GroupsFile): Route {
  if (route.page !== "project" || route.item === null) return route
  const item = items.find((i) => i.key === `${route.project}:${route.item}`)
  if (!item) return route
  if (item.state === "cancelled") return route.phase === null ? route : { ...route, phase: null }
  const { group, phase } = placeOf(item, groups)
  if (phase === route.phase) return route
  return { ...route, phase, open: [...new Set([...route.open, group])] }
}

/** Why a file is not there, in one sentence; `name` is the file. */
export const unavailable = (file: Loaded<unknown> & { ok: false }, what: string, name: string) =>
  file.reason === "missing" ? `No data about ${what} yet.` : `${name} could not be read.`

export function App() {
  const hash = useHash()
  const owner = useOwner()
  const language = owner.state?.profile?.language ?? null
  const locale = useMemo(() => formats(supportedLocale(language)), [language])
  const data = useData(owner.person)
  const published = data.plan?.ok ? data.plan.data : null
  const { items, learn } = useNewerQuestions(published?.items ?? NO_ITEMS, owner.person, owner.viewer.login)
  // A question that the service has shown to be newer replaces its item here, before anything reads it.
  const plan = useMemo(() => published && { ...published, items }, [published, items])
  const wishes = useMemo(() => wishesByProject(plan?.items ?? NO_ITEMS), [plan])
  const groups = useMemo(() => (data.groups?.ok ? data.groups.data : noGroups()), [data.groups])
  const { route, moved } = useMemo(() => {
    const asked = parseHash(hash)
    // Without the groups the place of an item is not known yet.
    if (asked.page !== "project" || !data.groups) return { route: asked, moved: false }
    // An old phase name of an address opens the box that holds it now.
    const named = asked.phase === null ? asked : { ...asked, phase: resolvePhase(groups, asked.project, asked.phase) }
    const route = follow(named, plan?.items ?? NO_ITEMS, groups)
    const shown = plan && route.page === "project" ? ofProject(route, plan.items, groups) : route
    return { route: shown, moved: route !== named }
  }, [hash, data.groups, groups, plan])
  // The address is corrected without a new history entry.
  useEffect(() => {
    if (moved) redirect(route)
  }, [moved, route])
  // Hidden projects are not searched.
  const searched = useMemo(() => plan?.items.filter((i) => !groups.projects.get(i.project)?.hidden) ?? NO_ITEMS, [plan, groups])
  const now = useNow(60_000, plan)
  const colours = useMemo(() => projectColours(plan?.items ?? NO_ITEMS), [plan])
  // Also where the address stays, a chosen search result asks the graph for its card.
  const [picked, setPicked] = useState<{ box: string } | null>(null)
  const order = owner.state?.order ?? null
  const saved = useMemo(() => (owner.state ? savedKeys(owner.state) : undefined), [owner.state])
  const questions = useMemo(
    () => (plan && data.groups ? questionsOf(plan.items, now, projectOrder(plan.items, groups, order), saved) : null),
    [plan, data.groups, groups, order, saved, now],
  )
  const answers = useAnswers(owner, learn)
  // Until the saved answers have been read once, the number would count answered questions too.
  const waiting = questions && owner.state?.canWrite ? sections(questions, saved, reminders(reminding(owner.state), now)).waiting.length : null
  // The old page's address becomes the address of the item in its project.
  const oldKey = route.page === "item" ? route.key : null
  useEffect(() => {
    if (oldKey === null || !plan || !data.groups) return
    const item = plan.items.find((i) => i.key === oldKey)
    if (item) redirect(jumpTo(item, groups, { page: "projects" }))
  }, [oldKey, plan, data.groups])
  const projectWishes = route.page === "project" ? wishes.get(route.project)?.length ?? 0 : 0
  const wishesExit = useRef<WishesExit | null>(null)
  return (
    <Locale value={locale}>
    <Colours value={colours}>
    <Shell
      route={route}
      waiting={waiting}
      path={pathOf(route, groups, plan?.items ?? NO_ITEMS)}
      pathControls={route.page === "project" && projectWishes > 0 && (
        <Button id="project-wishes-trigger" size="lg" variant="ghost" className="ml-auto shrink-0 px-2"
          aria-expanded={!!route.wishes} onClick={() => {
            const next = { ...route, wishes: !route.wishes }
            wishesExit.current = route.wishes ? { address: hrefOf(next), reason: "switch" } : null
            navigate(next)
          }}>
          Wishes ({locale.number(projectWishes)})
        </Button>
      )}
      generated={plan?.generated ?? null}
      keeperReadAt={plan?.keeperReadAt ?? null}
      headSeq={plan?.headSeq ?? null}
      user={<UserMenu key={owner.viewer.login ?? ""} owner={owner} groups={groups} />}
      search={
        <Search
          key={owner.person}
          items={searched}
          nameOf={(project) => projectName(groups, project)}
          plainOf={(item) => plainTitle(groups, item)}
          project={route.page === "project" ? route.project : null}
          pick={(item) => {
            const to = jumpTo(item, groups, route)
            if (to.phase !== null) setPicked({ box: phaseBox(to.phase) })
            navigate(to)
          }}
        />
      }
    >
      <div key={owner.person} className="flex h-full flex-col">
        <Page {...{ route, address: hash, picked, data, plan, groups, owner, answers, questions, now, wishes, wishesExit }} />
      </div>
    </Shell>
    </Colours>
    </Locale>
  )
}

/** Every page shows what it can without the files it does not need. */
interface PageProps {
  route: Route
  /** The address `route` was read from. */
  address: string
  /** The card of the search result chosen last. */
  picked: { box: string } | null
  data: Data
  plan: PlanFile | null
  groups: GroupsFile
  owner: Owner
  answers: Answers
  questions: Question[] | null
  wishes: Map<string, WishRow[]>
  wishesExit: RefObject<WishesExit | null>
  now: number
}

function Page({ route, address, picked, data, plan, groups, owner, answers, questions, now, wishes, wishesExit }: PageProps) {
  /** What the list of questions is narrowed to; it lasts while one of them is open. */
  const view = useState<QuestionsView>({ project: null, show: "all" })
  const pastView = useState<PastView>(ALL_PAST)
  /** The question that was open last, while the pages of the questions are. */
  const cameFrom = useRef<string | null>(null)
  useEffect(() => {
    if (route.page !== "questions") cameFrom.current = null
    else if (route.key !== null) cameFrom.current = route.key
  }, [route])
  const planNote = !data.plan ? "Loading the plan…" : data.plan.ok ? null : unavailable(data.plan, "the plan", "plan.json")
  const unread = plan && plan.unreadable > 0 && <Note>{plan.unreadable} entries of plan.json could not be read and are not shown.</Note>
  if (route.page === "telemetry") return <TelemetryPage groups={groups} agents={data.agents?.ok ? data.agents.data : plan?.agentsView ?? undefined} />
  // The settings come from their own file.
  if (route.page === "settings") {
    return (
      <div className="min-h-0 flex-1 overflow-auto">
        <SettingsPage owner={owner} />
      </div>
    )
  }
  // The pages of agents and pull requests stand without the plan; only the links to items need it.
  if (route.page === "now" || route.page === "pulls") {
    return (
      <>
        {planNote && <Note>{planNote} Items are not linked.</Note>}
        {unread}
        <div className="min-h-0 flex-1 overflow-auto">
          {route.page === "now" ? (
            <NowPage plan={plan} agents={data.agents} groups={groups} />
          ) : (
            <PullsPage pulls={data.pulls} items={plan?.items ?? NO_ITEMS} groups={groups} />
          )}
        </div>
      </>
    )
  }
  // Names, hidden projects and grouping come from the groups file, so these pages wait for it.
  if (!plan || !data.groups) {
    const title = route.page === "projects" ? "Projects" : route.page === "questions" ? "Questions" : route.page === "decisions" ? "Decisions" : null
    return <>{title && <div className="px-3 pt-3"><PageTitle>{title}</PageTitle></div>}<Note>{planNote ?? "Loading the groups…"}</Note></>
  }
  return (
    <>
      {!data.groups.ok && <GroupsNote reason={data.groups.reason} />}
      {groups.unreadable > 0 && <Note>{groups.unreadable} entries of groups.json could not be read and are skipped.</Note>}
      {unread}
      <div className="min-h-0 flex-1 overflow-auto">
        {route.page === "project" ? (
          <ProjectPage wishes={wishes.get(route.project)} wishesExit={wishesExit} key={route.project} address={address} picked={picked} items={plan.items} groups={groups}
            deployment={plan.deploymentProgress.get(route.project)} route={route} answers={owner.state ? savedKeys(owner.state) : undefined} />
        ) : route.page === "questions" ? (
          route.key === null && route.history ? (
            <HistoryPage items={plan.items} groups={groups} owner={owner} now={now} view={pastView} cameFrom={cameFrom} />
          ) : route.key === null ? (
            <QuestionsPage questions={questions!} groups={groups} owner={owner} now={now} cameFrom={cameFrom} view={view} />
          ) : (
            <OneQuestion itemKey={route.key} questions={questions!} {...{ plan, groups, owner, answers, now }} />
          )
        ) : route.page === "decisions" ? (
          <DecisionsPage plan={plan} groups={groups} route={route} />
        ) : route.page === "item" ? (
          !plan.items.some((i) => i.key === route.key) && <Note>There is no item {route.key} in the plan.</Note>
        ) : (
          <ProjectList wishes={wishes} items={plan.items} groups={groups} owner={owner} deployment={plan.deploymentProgress} />
        )}
      </div>
    </>
  )
}

type OneProps = Pick<PageProps, "groups" | "owner" | "answers" | "now"> & { itemKey: string; plan: PlanFile; questions: Question[] }

/** Also an item that no longer waits has its address, and shows what was saved. */
function OneQuestion({ itemKey, plan, questions, now, ...rest }: OneProps) {
  const index = useMemo(() => indexItems(plan.items), [plan])
  const item = index.byKey.get(itemKey)
  if (!item) {
    const answer = rest.owner.state?.answers.get(itemKey)
    const said = answer ? `Your answer: ${chosenWords(answer)}` : rest.owner.state?.unreadable.has(itemKey) ? UNREADABLE : null
    return (
      <>
        <Note>There is no item {itemKey} in the plan.</Note>
        {said && (
          <p data-testid="your-answer" className="px-3 py-2 text-sm [overflow-wrap:anywhere] sm:px-4">
            {said}
          </p>
        )}
      </>
    )
  }
  const question = questions.find((q) => q.item.key === itemKey) ?? describeQuestion(item, index, now)
  return <QuestionView key={itemKey} {...{ question, index, plan, now }} {...rest} />
}

function GroupsNote({ reason }: { reason: Failure }) {
  return (
    <p data-testid="groups-note" className="border-b bg-muted/50 px-3 py-1.5 text-xs text-muted-foreground sm:px-4">
      {reason === "missing" ? "No data about groups yet" : "groups.json could not be read"}: every phase stands in “{OTHER_NAME}”.
    </p>
  )
}
