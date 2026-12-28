import { useEffect, useRef, type RefObject } from "react"

interface PanelFocus {
  covered: boolean
  stage: HTMLElement | null
  phase: string | null
  marked: string | null
  listed: boolean
  wishesOpen: boolean
  entering: RefObject<boolean>
  dismissingWishes: RefObject<boolean>
}

/** Focus the active project panel after navigation and restore focus when it closes. */
export function useProjectPanelFocus({ covered, stage, phase, marked, listed, wishesOpen, entering, dismissingWishes }: PanelFocus) {
  const before = useRef<HTMLElement | null>(null)
  const hadWishes = useRef(false)
  useEffect(() => {
    const leftWishes = hadWishes.current && !wishesOpen
    hadWishes.current = wishesOpen
    if (leftWishes) {
      const trigger = document.getElementById("project-wishes-trigger")
      const dismissed = dismissingWishes.current || !marked || document.activeElement === trigger
      dismissingWishes.current = false
      if (dismissed) {
        trigger?.focus({ preventScroll: true })
        return
      }
    }
    if (!covered && !entering.current && !leftWishes) return
    const panel = stage?.querySelector<HTMLElement>('[data-testid="panel"]')
    if (!panel || panel.inert) return
    entering.current = false
    if (panel.contains(document.activeElement)) return
    if (covered && document.activeElement instanceof HTMLElement && document.activeElement !== document.body) before.current = document.activeElement
    panel.focus({ preventScroll: true })
  }, [covered, stage, phase, marked, listed, wishesOpen, entering, dismissingWishes])
  useEffect(() => {
    if (covered) return
    const held = before.current
    before.current = null
    if (held?.isConnected && (document.activeElement === document.body || document.activeElement === null)) held.focus({ preventScroll: true })
  }, [covered])
}
