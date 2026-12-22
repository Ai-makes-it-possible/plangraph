import type { ItemState } from "@/data/plan"

export const STATE: Record<ItemState, { label: string; dot: string; tint: string }> = {
  open: { label: "Open", dot: "bg-state-open", tint: "border-state-open/60 bg-state-open/12" },
  claimed: { label: "Being worked on", dot: "bg-state-claimed", tint: "border-state-claimed/70 bg-state-claimed/20" },
  in_review: { label: "In review", dot: "bg-state-review", tint: "border-state-review/70 bg-state-review/20" },
  done: { label: "Done", dot: "bg-state-done", tint: "border-state-done/60 bg-state-done/14" },
  cancelled: { label: "Cancelled", dot: "bg-muted-foreground", tint: "border-border" },
}
