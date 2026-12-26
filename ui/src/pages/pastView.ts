/** What the list of the past is narrowed to. It lasts while another page is open, so it stands apart from that page's script. */
import type { Narrowing } from "@/model/history"

/** How many rows are shown at first, and how many more each time. */
export const PORTION = 50

export interface PastView extends Narrowing {
  /** How many rows are shown. */
  shown: number
}

export const ALL_PAST: PastView = { project: null, days: null, query: "", shown: PORTION }
