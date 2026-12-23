import { useReactFlow, useReactFlowStoreApi, useViewportStore } from "@xyflow/react"
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react"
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

interface Painted extends Size {
  key: string
  nodes: CanvasNode[]
}

interface Props {
  sceneKey: string
  /** Ids of the open groups, the one opened last at the end. */
  open?: string[]
  nodes: CanvasNode[]
  selected: string | null
  address?: string
  readable: number
  floor?: number
}

/**
 * The view moves only when the reader opens a group or a phase, and then only as far as needed.
 * A panel or a window that changes its size keeps the centre and the zoom.
 */
export function useView({ sceneKey, open, nodes, selected, address, readable, floor }: Props) {
  const width = useViewportStore((s) => s.width)
  const height = useViewportStore((s) => s.height)
  const { viewportStore } = useReactFlowStoreApi()
  const { setViewport, getViewport } = useReactFlow()
  const painted = useRef<Painted | null>(null)
  const [ready, setReady] = useState<string | null>(null)
  const latest = useRef({ nodes, selected, open, address })
  latest.current = { nodes, selected, open, address }
  // Where a running move ends; the viewport itself is still on the way there.
  const goal = useRef<{ view: View; until: number } | null>(null)
  const revealing = useRef(false)
  // The one move that an arriving picture may still make: to the line of finished phases just clicked
  // (`fold`), to an opened group or to the chosen card. Every change of the address or of the
  // selection replaces it, and a move by the reader or with the focus drops it.
  const owed = useRef<{ address?: string; fold?: string } | null>(null)
  const drop = useCallback(() => void (owed.current = null), [])
  const ask = useCallback((fold: string) => void (owed.current = { address: location.hash, fold }), [])
  useLayoutEffect(() => {
    if (owed.current?.address !== address) owed.current = { address }
  }, [address])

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

  /** An opened box with its neighbours, at a readable size. */
  const opening = useCallback(
    (boxes: CanvasNode[], box: CanvasNode, size: Size) => {
      // Boxes inside the opened one, or around it, are no neighbours of it.
      const seen = boxes.filter((n) => n === box || (!inside(n.rect, box.rect) && !inside(box.rect, n.rect)))
      const keep = boxes.find((n) => n.id === latest.current.selected && inside(n.rect, box.rect))?.rect
      return focusView(seen.map((n) => n.rect), seen.indexOf(box), size, readable, keep)
    },
    [readable],
  )

  /** Of these areas the one of the group opened last. */
  const lastOpened = (areas: CanvasNode[]) => {
    const order = (latest.current.open ?? []).map(groupBox)
    return [...areas].sort((a, b) => order.indexOf(a.id) - order.indexOf(b.id)).at(-1)
  }

  /** The view for a new picture: what the reader looks at stays, then comes the pending move. */
  const step = useCallback(
    (was: Painted, boxes: CanvasNode[], size: Size): View => {
      if (floor !== undefined) return whole(boxes, size)
      const due = owed.current
      const from = keepCentre(current(), was, size)
      const same = was.nodes.filter((n) => boxes.some((m) => m.id === n.id))
      const turned = same.filter((n) => boxes.some((m) => m.id === n.id && (m.type !== n.type || m.data.unfolded !== n.data.unfolded)))
      const closed = turned.filter((n) => n.type === "area")
      const seenNow = (n: CanvasNode) => onScreen(n.rect, from, size)
      const chosen = same.find((n) => n.id === latest.current.selected && seenNow(n))
      const anchor = turned.find((n) => n.id === due?.fold) ?? chosen ?? turned.find(seenNow) ?? closed[0] ?? same.find(seenNow) ?? same[0]
      if (!anchor) return whole(boxes, size)
      const now = boxes.find((n) => n.id === anchor.id)!
      const view = { zoom: from.zoom, x: from.x + (anchor.rect.x - now.rect.x) * from.zoom, y: from.y + (anchor.rect.y - now.rect.y) * from.zoom }
      /** `to`, or all of the picture where nothing of it would be seen there. */
      const filled = (to: View) => (boxes.some((n) => onScreen(n.rect, to, size)) ? to : whole(boxes, size))
      if (!due) return filled(view)
      const line = boxes.find((n) => n.id === due.fold)
      if (line?.data.unfolded) {
        const area = areaOf(boxes, line)
        const opened = boxes.filter((n) => n.type === "phase" && n.rect.y > line.rect.y && areaOf(boxes, n) === area)
        return showOpened(view, line.rect, opened.map((n) => n.rect), size)
      }
      const added = (n: CanvasNode) => !was.nodes.some((m) => m.id === n.id && m.type === n.type)
      const area = line ? undefined : lastOpened(boxes.filter((n) => n.type === "area" && added(n)))
      // While the panel of the chosen card still takes its place, the selection brings it into view.
      const card = line || revealing.current ? undefined : boxes.find((n) => n.id === latest.current.selected && added(n))
      // A card chosen later goes before an opening that it is no part of.
      if (area && (!card || inside(card.rect, area.rect))) return opening(boxes, area, size)
      if (card) return revealIn(view, card.rect, areaOf(boxes, card), size)
      // What was closed is brought back where the reader was far inside it.
      return filled(closed.includes(anchor) ? reveal(view, now.rect, size) : view)
    },
    [floor, whole, opening, current],
  )

  // A picked box is brought into view; the size is read after the panel it opens has taken its place.
  useLayoutEffect(() => {
    if (selected === null || !painted.current) return
    owed.current = { address: latest.current.address }
    revealing.current = true
    let frame = requestAnimationFrame(() => {
      frame = requestAnimationFrame(() => {
        revealing.current = false
        const was = painted.current!
        const { width, height } = viewportStore.getState()
        const size = { width, height }
        const view = keepCentre(current(), was, size)
        painted.current = { ...was, width, height }
        const box = owed.current ? latest.current.nodes.find((n) => n.id === selected) : undefined
        if (box) drop()
        move(box ? revealIn(view, box.rect, areaOf(latest.current.nodes, box), size) : view)
      })
    })
    return () => {
      cancelAnimationFrame(frame)
      revealing.current = false
    }
  }, [selected, viewportStore, current, move, drop])

  // Positions change only with the scene, so hovering does not move the view.
  useEffect(() => {
    if (!width || !height) return
    const size = { width, height }
    const boxes = latest.current.nodes
    const was = painted.current
    if (!was) {
      // A picture that starts with open groups starts at the last one opened.
      const area = lastOpened(boxes.filter((n) => n.type === "area"))
      const view = area ? opening(boxes, area, size) : whole(boxes, size)
      const box = boxes.find((n) => n.id === latest.current.selected)
      move(box ? revealIn(view, box.rect, areaOf(boxes, box), size) : view, false)
      drop()
    } else if (was.key !== sceneKey) {
      move(step(was, boxes, size))
      if (!revealing.current) drop()
    } else if (revealing.current) {
      return
    } else if (was.width !== width || was.height !== height) {
      move(keepCentre(current(), was, size), false)
    }
    painted.current = { key: sceneKey, nodes: boxes, width, height }
    let frame = requestAnimationFrame(() => {
      frame = requestAnimationFrame(() => setReady(sceneKey))
    })
    return () => cancelAnimationFrame(frame)
  }, [sceneKey, width, height, whole, opening, step, current, move, drop])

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
