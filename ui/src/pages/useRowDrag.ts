import { useEffect, useRef, useState } from "react"

/** Moves a project row while its handle is held, by the pointer alone. */
export function useRowDrag(moveTo: (name: string, target: string) => void) {
  const [dragged, setDragged] = useState<string | null>(null)
  const move = useRef(moveTo)
  move.current = moveTo

  useEffect(() => {
    if (dragged === null) return
    const own = () => document.querySelector<HTMLElement>(`[data-project="${CSS.escape(dragged)}"]`)
    const follow = (event: PointerEvent) => {
      const from = own()
      const row = document.elementFromPoint(event.clientX, event.clientY)?.closest<HTMLElement>("[data-project]")
      if (!from || !row || row === from || row.parentElement !== from.parentElement) return
      const box = row.getBoundingClientRect()
      const half = box.top + box.height / 2
      // Only past the middle, so that rows of unlike height do not swap back and forth.
      const below = from.compareDocumentPosition(row) & Node.DOCUMENT_POSITION_FOLLOWING
      if (below ? event.clientY >= half : event.clientY <= half) move.current(dragged, row.dataset.project!)
    }
    const end = () => setDragged(null)
    addEventListener("pointermove", follow)
    addEventListener("pointerup", end)
    addEventListener("pointercancel", end)
    return () => {
      removeEventListener("pointermove", follow)
      removeEventListener("pointerup", end)
      removeEventListener("pointercancel", end)
    }
  }, [dragged])

  return [dragged, setDragged] as const
}
