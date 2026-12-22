import type { Rect } from "./geometry"

const AXES = { ArrowRight: [1, 0], ArrowLeft: [-1, 0], ArrowDown: [0, 1], ArrowUp: [0, -1] } as const
export type ArrowKey = keyof typeof AXES

export const isArrowKey = (key: string): key is ArrowKey => key in AXES

/** The nearest box in the direction of the key; straight ahead counts more than aside. */
export function nextBox(boxes: (Rect & { id: string })[], from: string, key: ArrowKey): string | null {
  const here = boxes.find((b) => b.id === from)
  if (!here) return null
  const [ax, ay] = AXES[key]
  let best: { id: string; score: number } | null = null
  for (const box of boxes) {
    const dx = box.x + box.width / 2 - (here.x + here.width / 2)
    const dy = box.y + box.height / 2 - (here.y + here.height / 2)
    const ahead = dx * ax + dy * ay
    if (box.id === from || ahead <= 1) continue
    const score = ahead + 2.5 * Math.abs(dx * ay + dy * ax)
    if (!best || score < best.score) best = { id: box.id, score }
  }
  return best?.id ?? null
}
