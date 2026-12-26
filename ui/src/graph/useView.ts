import { useReactFlow, useReactFlowStoreApi, useViewportStore } from "@xyflow/react"
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react"
import { onStep, parseHash } from "@/lib/route"
import { boundsOf, inside, type Rect } from "@/model/geometry"
import { AREA, groupBox } from "@/model/scene"
import { fitView, focusView, keepCentre, PINNED, reveal, revealIn, showOpened, startView, type Size, type View } from "@/model/view"

const MOVE_MS = 220

export interface CanvasNode {
  id: string
  type: string
  rect: Rect
  data: Record<string, unknown>
}

const areaOf = (nodes: CanvasNode[], box: CanvasNode) => nodes.find((n) => n.type === "area" && n !== box && inside(box.rect, n.rect))?.rect

const onScreen = (box: Rect, view: View, size: Size) =>
  box.x * view.zoom + view.x < size.width &&
  (box.x + box.width) * view.zoom + view.x > 0 &&
  box.y * view.zoom + view.y < size.height &&
  (box.y + box.height) * view.zoom + view.y > 0

/** The box of a wish, once the picture holds what was asked for: a group open, finished phases shown. */
const there = (nodes: CanvasNode[], id: string | null) => nodes.find((n) => n.id === id && n.type !== "card" && n.data.unfolded !== false)

/** What the step from `from` to `to` asks for: the card it chooses, else the last of the groups it opens. */
function askedBy(from: string, to: string, selected: string | null) {
  const [a, b] = [parseHash(from), parseHash(to)]
  if (a.page !== "project" || b.page !== "project") return null
  if (selected !== null && (b.item !== null ? b.item !== a.item : b.phase !== a.phase)) return selected
  const group = b.open.filter((id) => !a.open.includes(id)).at(-1)
  return group === undefined ? null : groupBox(group)
}

interface Painted extends Size {
  key: string
  nodes: CanvasNode[]
  groups: string | undefined
}

interface Props {
  sceneKey: string
  /** A new picture is on its way. */
  pending?: boolean
  /** Ids of the open groups, the one opened last at the end. */
  open?: string[]
  nodes: CanvasNode[]
  selected: string | null
  /** The card of the search result chosen last; a new object asks for it anew. */
  picked?: { box: string } | null
  /** The box that gets the focus back; a first picture drawn after its panel closed shows it. */
  wanted?: { box: string } | null
  address?: string
  readable: number
  floor?: number
}

/**
 * The view moves only when the reader opens a group or a phase, and then only as far as needed.
 * A panel or a window that changes its size keeps the centre and the zoom.
 */
export function useView({ sceneKey, pending, open, nodes, selected, picked, wanted, address, readable, floor }: Props) {
  const width = useViewportStore((s) => s.width)
  const height = useViewportStore((s) => s.height)
  const { viewportStore } = useReactFlowStoreApi()
  const { setViewport, getViewport } = useReactFlow()
  const painted = useRef<Painted | null>(null)
  const [ready, setReady] = useState<string | null>(null)
  const latest = useRef({ nodes, selected, open, pending, wanted })
  latest.current = { nodes, selected, open, pending, wanted }
  // Where a running move ends; the viewport itself is still on the way there.
  const goal = useRef<{ view: View; until: number } | null>(null)
  const revealing = useRef(false)
  // The box the reader asked for last and has not been shown yet. Each step that asks for one
  // overwrites it; a move by the reader or with the focus, and Back, clear it.
  const wish = useRef<string | null>(null)
  const ask = useCallback((box: string) => void (wish.current = box), [])
  // The address read last, and whether the reader has stepped on from it. The page's own
  // corrections are no steps.
  const read = useRef(address)
  const stepped = useRef(false)
  const heard = useRef(picked)
  /** Nothing asked for before is shown any more. */
  const drop = useCallback(() => {
    wish.current = null
    stepped.current = false
  }, [])
  useEffect(
    () =>
      onStep((back) => {
        if (back) drop()
        else if (location.hash !== read.current) stepped.current = true
      }),
    [drop],
  )

  const current = useCallback(
    (): View => (goal.current && performance.now() < goal.current.until ? goal.current.view : getViewport()),
    [getViewport],
  )
  const move = useCallback(
    (view: View, animate = true) => {
      const still = !animate || matchMedia("(prefers-reduced-motion: reduce)").matches
      goal.current = { view, until: performance.now() + (still ? 0 : MOVE_MS) }
      void setViewport(view, { duration: still ? 0 : MOVE_MS })
    },
    [setViewport],
  )

  /** All of the picture, or what of it can be read. */
  const whole = useCallback(
    (boxes: CanvasNode[], size: Size) => {
      const rects = boxes.map((n) => n.rect)
      if (floor === undefined) return fitView(boundsOf(rects), size)
      return startView(rects, boxes.findIndex((n) => n.id === latest.current.selected), size, floor)
    },
    [floor],
  )

  /** The view that shows `box`: an opened group with its neighbours, finished phases below their line, or a card. */
  const towards = useCallback(
    (view: View, boxes: CanvasNode[], box: CanvasNode, size: Size): View => {
      if (box.type === "area") {
        // Boxes inside the opened one, or around it, are no neighbours of it.
        const seen = boxes.filter((n) => n === box || (!inside(n.rect, box.rect) && !inside(box.rect, n.rect)))
        const keep = boxes.find((n) => n.id === latest.current.selected && inside(n.rect, box.rect))?.rect
        return focusView(seen.map((n) => n.rect), seen.indexOf(box), size, readable, keep)
      }
      const area = areaOf(boxes, box)
      if (box.type !== "fold") return revealIn(view, box.rect, area, size)
      const opened = boxes.filter((n) => n.type === "phase" && n.rect.y > box.rect.y && areaOf(boxes, n) === area)
      return showOpened(view, box.rect, opened.map((n) => n.rect), size)
    },
    [readable],
  )

  /** The view that holds what is seen where a new picture puts it, or all of one that would leave none in view. */
  const held = useCallback(
    (was: Painted, boxes: CanvasNode[], size: Size): View => {
      if (floor !== undefined) return whole(boxes, size)
      const from = keepCentre(current(), was, size)
      const same = was.nodes.filter((n) => boxes.some((m) => m.id === n.id))
      const seen = same.filter((n) => onScreen(n.rect, from, size))
      const anchor = seen.find((n) => n.id === wish.current) ?? seen[0] ?? same[0]
      if (!anchor) return whole(boxes, size)
      const now = boxes.find((n) => n.id === anchor.id)!
      const view = { zoom: from.zoom, x: from.x + (anchor.rect.x - now.rect.x) * from.zoom, y: from.y + (anchor.rect.y - now.rect.y) * from.zoom }
      return boxes.some((n) => onScreen(n.rect, view, size)) ? view : whole(boxes, size)
    },
    [floor, whole, current],
  )

  // Read a step when its address arrives. Without an address, the selection makes the request.
  // A new scene can place its opened group before paint. In an existing view, other requests
  // wait two frames for any panel opened by the step to take its place.
  const [turn, setTurn] = useState(0)
  useLayoutEffect(() => {
    if (address === undefined) wish.current = selected
    else if (address !== read.current) {
      if (stepped.current) wish.current = askedBy(read.current!, address, selected) ?? wish.current
      stepped.current = false
      read.current = address
    }
    if (picked !== heard.current) {
      heard.current = picked
      wish.current = picked?.box ?? wish.current
    }
    if (wish.current === null || !painted.current) return
    revealing.current = true
    let frame = requestAnimationFrame(() => {
      frame = requestAnimationFrame(() => {
        revealing.current = false
        setTurn((n) => n + 1)
      })
    })
    return () => {
      cancelAnimationFrame(frame)
      revealing.current = false
    }
  }, [address, selected, picked])

  // Place a changed group layout before paint, so its buttons do not slide after appearing.
  const groups = open?.join(",")
  useLayoutEffect(() => {
    if (!width || !height) return
    const size = { width, height }
    const boxes = latest.current.nodes
    const was = painted.current
    const arrived = was?.key !== sceneKey
    if (!was) {
      // A picture that starts with open groups starts at the last one opened.
      const order = (latest.current.open ?? []).map(groupBox)
      const area = boxes.filter((n) => n.type === "area").sort((a, b) => order.indexOf(a.id) - order.indexOf(b.id)).at(-1)
      const view = area ? towards(current(), boxes, area, size) : whole(boxes, size)
      // A group asked for is where the picture starts anyway; a phase may lie outside of that.
      const { selected, wanted } = latest.current
      const box = boxes.find((n) => n.id === selected) ?? boxes.find((n) => n.type === "phase" && n.id === wanted?.box)
      move(box ? revealIn(view, box.rect, areaOf(boxes, box), size) : view, false)
      wish.current = null
    } else if (revealing.current && !arrived) {
      return
    } else {
      const view = arrived ? held(was, boxes, size) : keepCentre(current(), was, size)
      // The wish is shown by a picture that holds it; one that is still on its way is waited for.
      const wished = there(boxes, wish.current)
      const box = latest.current.pending || (revealing.current && wished?.type !== "area") ? undefined : wished
      if (box) wish.current = null
      if (box || arrived) {
        const groupChange = was.groups !== groups || box?.type === "area"
        move(box ? towards(view, boxes, box, size) : view, !groupChange)
      } else if (was.width !== width || was.height !== height) move(view, false)
    }
    painted.current = { key: sceneKey, nodes: boxes, groups, width, height }
    let frame = requestAnimationFrame(() => {
      frame = requestAnimationFrame(() => setReady(sceneKey))
    })
    return () => cancelAnimationFrame(frame)
  }, [sceneKey, groups, width, height, turn, whole, held, towards, current, move])

  const fit = useCallback(() => {
    drop()
    if (width && height) move(whole(latest.current.nodes, { width, height }))
  }, [width, height, whole, move, drop])

  /** Keeps a box that the keyboard reaches on screen. */
  const show = useCallback(
    (id: string) => {
      const box = latest.current.nodes.find((n) => n.id === id)
      const { width, height } = viewportStore.getState()
      if (!box || !width || !height) return
      const from = current()
      // Of an open area only its head takes the focus.
      const view =
        box.type === "area"
          ? reveal(from, { ...box.rect, height: AREA.head }, { width, height })
          : revealIn(from, box.rect, areaOf(latest.current.nodes, box), { width, height })
      if (view.x === from.x && view.y === from.y) return
      drop()
      move(view)
    },
    [viewportStore, current, move, drop],
  )

  /** Shows a box that gets the focus back, by the least move, once the canvas has its new size. */
  const showReturned = useCallback(
    (id: string) => {
      requestAnimationFrame(() =>
        requestAnimationFrame(() => {
          const box = latest.current.nodes.find((n) => n.id === id)
          const { width, height } = viewportStore.getState()
          if (!box || !width || !height) return
          const from = current()
          // Inside an open area it stays below the bar that may carry the area's name.
          const view = reveal(from, box.rect, { width, height }, areaOf(latest.current.nodes, box) && PINNED + 8)
          if (view.x === from.x && view.y === from.y) return
          drop()
          move(view)
        }),
      )
    },
    [viewportStore, current, move, drop],
  )

  /** The reader moves the view: a running move has ended where the view is, not at its goal. */
  const takeOver = useCallback(() => {
    goal.current = null
    drop()
  }, [drop])

  return { ready, fit, show, showReturned, takeOver, ask }
}
