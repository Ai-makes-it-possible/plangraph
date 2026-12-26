/** The page's colours follow the system; a profile may set them to light or dark instead. */
export type Colours = "system" | "light" | "dark"

export interface Rule {
  media?: { mediaText: string }
  cssRules?: ArrayLike<Rule>
}

const DARK = "(prefers-color-scheme: dark)"
/** The rules written for a dark system, kept so that they can be given back. */
const found = new WeakSet<Rule>()

/** Switches every rule written for a dark system on, off, or back to the system. */
export function forceColours(sheets: ArrayLike<ArrayLike<Rule>>, colours: Colours) {
  const media = colours === "system" ? DARK : colours === "dark" ? "all" : "not all"
  const visit = (rules: ArrayLike<Rule>) => {
    for (const rule of Array.from(rules)) {
      if (rule.media && (found.has(rule) || rule.media.mediaText === DARK)) {
        found.add(rule)
        rule.media.mediaText = media
      }
      if (rule.cssRules) visit(rule.cssRules)
    }
  }
  Array.from(sheets).forEach(visit)
}

export function applyColours(colours: Colours) {
  document.documentElement.style.colorScheme = colours === "system" ? "" : colours
  forceColours(
    Array.from(document.styleSheets, (sheet) => sheet.cssRules as unknown as ArrayLike<Rule>),
    colours,
  )
}
