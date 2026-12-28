import { useEffect, useRef, type RefObject } from "react"

export type WishesExit = { address: string; reason: "dismiss" | "switch" }
type ProjectFocus = "trigger" | "panel" | "inside-panel" | "other"

/** Choose the next focus target after wishes close, or keep the current focus. */
export function wishesExitFocus(
  reason: WishesExit["reason"] | "navigate" | null,
  panelShown: boolean,
  marked: boolean,
  focus: ProjectFocus,
): "trigger" | "panel" | null {
  if (reason === null) return null
  if (reason === "dismiss" || reason === "switch" || !panelShown) return focus === "trigger" ? null : "trigger"
  if (focus === "panel" || (marked && focus === "inside-panel")) return null
  return "panel"
}

interface PanelFocus {
  covered: boolean
  stage: HTMLElement | null
  phase: string | null
  marked: string | null
  listed: boolean
  wishesOpen: boolean
  entering: RefObject<boolean>
  wishesExit: RefObject<WishesExit | null>
}

/** Focus the active project panel after navigation and restore focus when it closes. */
export function useProjectPanelFocus({ covered, stage, phase, marked, listed, wishesOpen, entering, wishesExit }: PanelFocus) {
  const before = useRef<HTMLElement | null>(null)
  const hadWishes = useRef(false)
  useEffect(() => {
    const leftWishes = hadWishes.current && !wishesOpen
    hadWishes.current = wishesOpen
    const panel = stage?.querySelector<HTMLElement>('[data-testid="panel"]:not([inert])')
    if (leftWishes) {
      const exit = wishesExit.current
      wishesExit.current = null
      entering.current = false
      const trigger = document.getElementById("project-wishes-trigger")
      const active = document.activeElement
      const focus = trigger && active === trigger ? "trigger"
        : active === panel ? "panel"
        : panel?.contains(active) ? "inside-panel" : "other"
      const reason = exit?.address === location.hash ? exit.reason : "navigate"
      const target = wishesExitFocus(reason, panel != null, marked !== null, focus)
      const next = target === "trigger" ? trigger : target === "panel" ? panel : null
      next?.focus({ preventScroll: true })
      return
    }
    if ((!covered && !entering.current) || !panel) return
    entering.current = false
    if (panel.contains(document.activeElement)) return
    if (covered && document.activeElement instanceof HTMLElement && document.activeElement !== document.body) before.current = document.activeElement
    panel.focus({ preventScroll: true })
  }, [covered, stage, phase, marked, listed, wishesOpen, entering, wishesExit])
  useEffect(() => {
    if (covered) return
    const held = before.current
    before.current = null
    if (held?.isConnected && (document.activeElement === document.body || document.activeElement === null)) held.focus({ preventScroll: true })
  }, [covered])
}
