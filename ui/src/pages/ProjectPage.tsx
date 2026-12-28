import { ChevronDown, ChevronRight, List, Network, X } from "lucide-react"
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ComponentProps, type ReactNode, type RefObject } from "react"
import { Progress } from "@/components/Progress"
import { Button } from "@/components/ui/button"
import type { DeploymentCounts } from "@/data/deployment"
import { projectName, type GroupsFile } from "@/data/groups"
import type { Item } from "@/data/plan"
import type { CanvasNode } from "@/graph/Canvas"
import { FitButton } from "@/graph/FitButton"
import type { GroupCanvas } from "@/graph/GroupCanvas"
import { GroupList } from "@/graph/GroupList"
import { Needs } from "@/graph/nodes"
import { PhasePanel } from "@/graph/PhasePanel"
import { useScene } from "@/graph/useScene"
import { indexItems } from "@/model/details"
import { useFormats } from "@/lib/locale"
import { hrefOf, navigate, redirect, type ProjectRoute } from "@/lib/route"
import { usePhone } from "@/lib/useMedia"
import { useSize } from "@/lib/useSize"
import { useStoredFlag } from "@/lib/useStored"
import { isFinished } from "@/model/counts"
import { deployedText } from "@/model/projects"
import { groupBox, linkPath, linksOf, phaseBox, restLinks, type Link } from "@/model/scene"
import { boxedOf, buildTree, OTHER, UNSORTED, unsortedOf, type PhaseNode } from "@/model/tree"
import { READABLE_ZOOM } from "@/model/view"
import { Legend } from "@/shell/Legend"
import { lazyPart, LoadAgain, Unloaded } from "@/shell/lazyPage"
import { Note } from "@/shell/Note"
import type { WishRow } from "@/model/wishes"
import type { ProjectWishes as WishesPanel } from "./ProjectWishes"
import { useProjectPanelFocus, type WishesExit } from "./useProjectPanelFocus"
import { ItemDetails } from "./ItemDetails"

const ProjectWishes = lazyPart<ComponentProps<typeof WishesPanel>>(
  () => import("./ProjectWishes").then((module) => module.ProjectWishes), <Note>Loading wishes…</Note>,
  ({ close }) => <Button onClick={close}>Close wishes</Button>,
)

const NOTHING = "There is nothing to show for this project in the plan."

const loadGraph = () => import("@/graph/GroupCanvas")
/** The graph of the groups; the graph library comes with it. */
const Graph = lazyPart<ComponentProps<typeof GroupCanvas> & { list: ReactNode }>(
  () => loadGraph().then((m) => m.GroupCanvas),
  <Note>Laying out the graph…</Note>,
  ({ list }) => (
    <>
      <Unloaded what="graph" />
      {list}
    </>
  ),
)

interface Props {
  wishes?: WishRow[]
  wishesExit: RefObject<WishesExit | null>
  items: Item[]
  groups: GroupsFile
  deployment?: DeploymentCounts
  route: ProjectRoute
  /** The address `route` was read from. */
  address: string
  /** The item keys an answer is saved for, once read. */
  answers: ReadonlySet<string> | undefined
  /** The card of the search result chosen last. */
  picked: { box: string } | null
}

/** Show the project, its recorded delivery totals and the selected phase or item. */
export function ProjectPage({ items, groups, deployment, route, address, answers, picked, wishes, wishesExit }: Props) {
  const { plural } = useFormats()
  const wishesOpen = !!(wishes?.length && route.wishes)
  const index = useMemo(() => indexItems(items), [items])
  const tree = useMemo(() => buildTree(items, route.project, groups), [items, route.project, groups])
  const boxes = useMemo(() => boxedOf(tree), [tree])
  const unsorted = useMemo(() => unsortedOf(tree), [tree])
  const named = useMemo(() => boxes.groups.flatMap((g) => g.phases).find((p) => p.name === route.phase), [boxes, route.phase])
  // The list of the unsorted is open by its own line, and for an address of anything in it.
  const listed =
    !named &&
    unsorted !== null &&
    (route.phase === null
      ? route.open.includes(OTHER)
      : route.phase === UNSORTED || tree.groups.some((g) => g.id === OTHER && g.phases.some((p) => p.name === route.phase)))
  const phase = named ?? (listed ? unsorted : undefined)
  const openList = [...new Set([...route.open, ...(phase ? [phase.group] : [])])].filter((id) => tree.groups.some((g) => g.id === id))
  const boxedOpen = openList.filter((id) => id !== OTHER)
  const openKey = JSON.stringify(openList)
  const open = useMemo(() => new Set<string>(openList), [openKey])
  // A finished phase that the address names shows the finished ones of its group.
  const unfoldedList = [...new Set([...(route.unfolded ?? []), ...(named && isFinished(named.counts) ? [named.group] : [])])]
  const unfoldedKey = JSON.stringify(unfoldedList)
  const unfolded = useMemo(() => new Set<string>(unfoldedList), [unfoldedKey])
  const marked = route.item === null ? null : `${route.project}:${route.item}`

  // The address holds every group and finished fold that is seen open, so that the next jump or a reload keeps them.
  const unsaid = boxedOpen.some((id) => !route.open.includes(id)) || unfoldedList.some((id) => !route.unfolded?.includes(id))
  useLayoutEffect(() => {
    if (unsaid) redirect({ ...route, open: [...new Set([...route.open, ...boxedOpen])], unfolded: unfoldedList })
  }, [unsaid, route])

  const phone = usePhone()
  const [graphOnPhone, setGraphOnPhone] = useState(false)
  const drawn = !phone || graphOnPhone
  // A panel that lies over the list or the graph takes the focus, and what it covers is inert.
  const covered = (phase !== undefined && (phone || route.graph)) || (!phase && marked !== null && phone)
  // The graph of the groups is drawn from when it is first in view; the address of a phase graph opens over it.
  const [seen, setSeen] = useState(false)
  if (!seen && !covered) setSeen(true)
  const inView = seen || !covered
  const [stage, setStage] = useState<HTMLDivElement | null>(null)
  const size = useSize(stage)
  // The width of the phase panel (sm:w-80, xl:w-[26rem]); an opened group leaves room for it.
  const beside = phone || !size ? 0 : size.width >= 1280 ? 416 : 320
  const asked = drawn && inView && boxes.groups.length > 0
  const shown = useScene(boxes, boxedOpen, unfoldedList, asked ? size : undefined, beside)
  const [allLinks, setAllLinks] = useStoredFlag("plangraph-ui.all-links")
  const [arrows, setArrows] = useState(false)
  const fit = useRef<() => void>(null)
  const name = projectName(groups, route.project)
  const deployed = deployedText(deployment, tree.counts.done)

  // The box to focus after a step.
  const [wanted, setWanted] = useState<{ box: string } | null>(null)

  /** Keep the visible boxes in the next address and record an explicit wishes exit. */
  const go = (over: Partial<ProjectRoute>, reason?: WishesExit["reason"]) => {
    const next = { ...route, open: openList, unfolded: unfoldedList, ...over }
    if (reason) wishesExit.current = { address: hrefOf(next), reason }
    navigate(next)
  }
  const noPhase = { phase: null, item: null, graph: false }
  const without = (list: string[], id: string) => list.filter((other) => other !== id)
  const toggle = (group: string) => {
    setWanted({ box: groupBox(group) })
    if (open.has(group)) {
      const keeps = phase?.group !== group
      go({ open: without(openList, group), unfolded: without(unfoldedList, group), ...(keeps ? {} : noPhase) })
    } else {
      go({ open: [...openList, group] })
    }
  }
  const toggleFinished = (group: string) => {
    if (!unfolded.has(group)) return go({ unfolded: [...unfoldedList, group] })
    const hides = named?.group === group && isFinished(named.counts)
    go({ unfolded: without(unfoldedList, group), ...(hides ? noPhase : {}) })
  }
  // The reader who opens a phase goes on in its panel.
  const entering = useRef(false)
  const openPhase = (next: PhaseNode) => {
    if (next.name === route.phase && route.item === null && !route.graph) {
      return stage?.querySelector<HTMLElement>('[data-testid="panel"]')?.focus({ preventScroll: true })
    }
    entering.current = true
    go({ open: without(openList, OTHER), phase: next.name, item: null, graph: false })
  }
  // The line of the unsorted gets the focus back once its list is closed.
  const line = useRef<HTMLButtonElement>(null)
  const returning = useRef(false)
  useEffect(() => {
    if (listed || !returning.current) return
    returning.current = false
    line.current?.focus({ preventScroll: true })
  }, [listed])
  const closePanel = () => {
    if (listed) {
      returning.current = true
      go({ open: without(openList, OTHER), ...noPhase })
      return
    }
    if (phase) setWanted({ box: phaseBox(phase.name) })
    go(noPhase)
  }
  const toggleUnsorted = () => {
    if (listed) return closePanel()
    entering.current = true
    go({ open: [...openList, OTHER], ...noPhase })
  }
  const closeAll = () => go({ open: [], unfolded: [], ...noPhase })
  const closeItem = () => go({ item: null })
  /** Close wishes by button or Escape and return to the header trigger. */
  const closeWishes = () => go({ wishes: false }, "dismiss")
  const escape = useRef(() => {})
  escape.current = () => {
    if (wishesOpen) closeWishes()
    else if (marked !== null && !route.graph) closeItem()
    else if (phase || route.phase !== null) closePanel()
    else if (open.size) closeAll()
  }
  useEffect(() => {
    const supportsPopover = globalThis.CSS?.supports?.("selector(:popover-open)")
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented) return
      // The browser dismisses an open full-title popover after the keydown handlers.
      if (supportsPopover && document.querySelector("[data-full-title]:popover-open")) return
      escape.current()
    }
    addEventListener("keydown", onKey)
    return () => removeEventListener("keydown", onKey)
  }, [])

  useEffect(() => {
    document.title = phase ? `${phase.label} · ${name}` : name
  }, [name, phase])

  // The graph library and the layout are fetched, and its worker started, only for a graph that is asked for.
  useEffect(() => {
    if (!asked) return
    // On their way while the boxes are measured; a failed load is told where the part is used.
    loadGraph().catch(() => {})
    import("@/model/engine").then(
      (engine) => engine.warmUp(),
      () => {},
    )
  }, [asked])

  const scene = shown?.scene
  const actions = useRef({ toggle, toggleFinished, openPhase })
  actions.current = { toggle, toggleFinished, openPhase }
  const nodes = useMemo(
    (): CanvasNode[] =>
      (scene?.boxes ?? []).map((box) => ({
        id: box.id,
        type: box.kind === "group" ? "card" : box.kind,
        rect: box.rect,
        data: box.phase
          ? { phase: box.phase, hue: box.group.hue, selected: box.phase.name === route.phase, open: (p: PhaseNode) => actions.current.openPhase(p) }
          : box.kind === "fold"
            ? { group: box.group, finished: box.finished, unfolded: box.unfolded, toggle: (id: string) => actions.current.toggleFinished(id) }
            : { group: box.group, toggle: (id: string) => actions.current.toggle(id) },
      })),
    [scene, route.phase],
  )
  const rects = useMemo(() => new Map((scene?.boxes ?? []).map((b) => [b.id, b.rect])), [scene])
  // A route around boxes is worked out once per picture, not again for every hover.
  const paths = useMemo(() => new Map<string, string>(), [scene])
  const path = useCallback(
    (link: Link) => {
      const key = JSON.stringify([link.id, link.plain === true])
      let found = paths.get(key)
      if (found === undefined) paths.set(key, (found = linkPath(scene!, rects, link)))
      return found
    },
    [scene, rects, paths],
  )
  const heads = useMemo(() => new Map(boxes.groups.map((g) => [groupBox(g.id), { name: g.name, hue: g.hue }])), [boxes])
  const arrowsOf = useCallback((box: string) => linksOf(boxes, shown?.open ?? new Set(), box, shown?.unfolded), [boxes, shown])
  // At rest only the arrows between the phases of an open group; all of them by the switch.
  const restShown = useMemo(
    () =>
      allLinks && shown?.scene
        ? restLinks(boxes, shown.open, true, shown.unfolded)
        : (scene?.links ?? []).filter((l) => l.source.startsWith("p:") && l.target.startsWith("p:")),
    [scene, allLinks, boxes, shown],
  )

  const details = marked !== null && (
    <ItemDetails key={marked} itemKey={marked} index={index} groups={groups} route={route} answered={!!answers?.has(marked)} />
  )
  // A cancelled item has no box and no phase panel; its details stand alone.
  const alone = !phase && marked !== null && (
    <aside inert={wishesOpen} tabIndex={-1} data-testid="panel" aria-label="Item" className="absolute inset-0 z-10 flex flex-col bg-card sm:static sm:w-80 sm:shrink-0 sm:border-l xl:w-[26rem]">
      <Button variant="ghost" size="icon-lg" className="mt-1 mr-2 self-end" aria-label="Close the item" onClick={closeItem}>
        <X />
      </Button>
      <div className="min-h-0 flex-1 overflow-auto">{details}</div>
    </aside>
  )
  useProjectPanelFocus({ covered, stage, phase: route.phase, marked, listed, wishesOpen, entering, wishesExit })

  if (!tree.groups.length && marked === null && !wishesOpen) return <Note>{NOTHING}</Note>

  const list = (
    <GroupList
      tree={boxes}
      open={open}
      unfolded={unfolded}
      selected={route.phase}
      toggle={toggle}
      toggleFinished={toggleFinished}
      openPhase={openPhase}
    />
  )

  return (
    <div className="flex h-full flex-col">
      {/* On the phone an opened phase is a page of its own. */}
      <div className={`flex flex-wrap items-center gap-2 border-b px-3 py-1 sm:px-4 ${phone && (phase || alone || wishesOpen) ? "hidden" : ""}`}>
        {tree.counts.total > 0 && (
          <>
            <div className="flex flex-wrap items-baseline gap-x-2 text-xs text-muted-foreground">
              <p>{plural(boxes.groups.length, "group")}</p>
              {tree.counts.done > 0 && (
                <p data-testid="project-deployment">
                  {deployed.summary ?? "Deployment not known"}
                </p>
              )}
            </div>
            <div data-testid="project-counts" className="w-full sm:w-auto">
              <Legend counts={tree.counts} bar={<Progress counts={tree.counts} label={`${name}: share done`} number />} />
            </div>
          </>
        )}
        <div inert={wishesOpen} className="ml-auto flex flex-wrap justify-end gap-2">
          {unsorted && (
            <Button ref={line} variant="outline" data-testid="unsorted" className="h-10" aria-expanded={listed} onClick={toggleUnsorted}>
              {listed ? <ChevronDown /> : <ChevronRight />}
              {`Not sorted yet: ${unsorted.counts.total}`}
              <Needs count={unsorted.counts.needs} short />
            </Button>
          )}
          {drawn && (
            <>
              <Button variant="outline" className="h-10" role="switch" aria-checked={allLinks} onClick={() => setAllLinks(!allLinks)}>
                <span aria-hidden className={`size-3 rounded-sm border ${allLinks ? "border-ring bg-ring" : ""}`} />
                Show all links
              </Button>
              <FitButton fit={fit} />
            </>
          )}
          <Button variant="outline" className="h-10" disabled={!open.size} onClick={closeAll}>
            <X /> Close all
          </Button>
          {phone && (
            <Button variant="outline" className="h-10" onClick={() => setGraphOnPhone(!graphOnPhone)}>
              {graphOnPhone ? <List /> : <Network />}
              {graphOnPhone ? "Show list" : "Show graph"}
            </Button>
          )}
        </div>
      </div>
      <div ref={setStage} className="relative flex min-h-0 flex-1">
        <div inert={covered || wishesOpen} className="relative min-w-0 flex-1 overflow-auto">
          {!boxes.groups.length ? (
            <Note>{tree.counts.total ? "No item of this project is in a group." : NOTHING}</Note>
          ) : !drawn ? (
            list
          ) : !inView ? null : shown?.error ? (
            <>
              <Note>The graph could not be laid out: {shown.error}. The list shows the same groups. <LoadAgain /></Note>
              {list}
            </>
          ) : scene ? (
            <Graph
              key={route.project}
              list={list}
              sceneKey={shown!.key}
              pending={shown!.pending}
              open={[...shown!.open]}
              address={address}
              heads={heads}
              label={`Groups and phases of ${name}`}
              nodes={nodes}
              links={restShown}
              readable={READABLE_ZOOM}
              onArrows={setArrows}
              path={path}
              arrowsOf={arrowsOf}
              selected={route.phase === null ? null : phaseBox(route.phase)}
              wanted={wanted}
              picked={picked}
              fitRef={fit}
            />
          ) : (
            <Note>Laying out the graph…</Note>
          )}
          {/* Lies over the graph, so that the graph does not move when arrows come and go. */}
          {drawn && arrows && (
            <p className="pointer-events-none absolute bottom-2 left-2 rounded bg-background/90 px-2 py-0.5 text-xs text-muted-foreground">
              Arrows point at what waits · thicker = more
            </p>
          )}
        </div>
        {phase && (!phone || !wishesOpen) && (
          <PhasePanel
            key={phase.name}
            phase={phase}
            groupName={listed ? null : tree.groups.find((g) => g.id === phase.group)!.name}
            hue={tree.groups.find((g) => g.id === phase.group)!.hue}
            marked={marked}
            graph={route.graph}
            inert={wishesOpen}
            setGraph={(graph) => go({ graph })}
            mark={(item) => go({ item: item.id, graph: false })}
            details={details}
            unmark={closeItem}
            close={closePanel}
          />
        )}
        {(!phone || !wishesOpen) && alone}
        {wishesOpen && <ProjectWishes rows={wishes!} groups={groups} close={closeWishes} />}
      </div>
    </div>
  )
}
