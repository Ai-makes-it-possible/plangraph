import { expect, test } from "vitest"
import { wishesExitFocus } from "./useProjectPanelFocus"

test.each([
  ["close or Escape", "dismiss", true, true, "other", "trigger"],
  ["header switch", "switch", true, true, "trigger", null],
  ["item link", "navigate", true, true, "other", "panel"],
  ["phase breadcrumb", "navigate", true, false, "other", "panel"],
  ["Back without a panel", "navigate", false, false, "other", "trigger"],
  ["Back with a panel", "navigate", true, false, "trigger", "panel"],
  ["wishes were closed", null, true, true, "other", null],
] as const)("%s", (_label, reason, panelShown, marked, focus, target) => {
  expect(wishesExitFocus(reason, panelShown, marked, focus)).toBe(target)
})
