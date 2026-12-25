/** The words for whether the session that has to act on a saved answer has taken it. */
import type { Answer, Way } from "@/data/owner"
import { askerLine, stamp } from "@/lib/format"

/** A take by the named session says more than a line to the asker that is not taken. */
const followed = ({ way, delivery }: Answer): Way | null => (way && (way.state === "taken" || delivery !== "confirmed") ? way : null)

/** One line for a row of the list; null where nothing is said of who reads it. */
export function wayLine(answer: Answer): string | null {
  const way = followed(answer)
  if (way) return askerLine(way)
  const { to, delivery } = answer
  if (!to) return null
  return delivery === "confirmed" ? `Taken by ${to}` : `Not read by ${to} yet`
}

/** The line of a request for information, which nothing sends to a session. */
export function requestLine(request: Answer): string | null {
  if (request.delivery === "confirmed") return timedWayLine(request)
  return "The request is saved and waits until a session of the project reads it; nobody is told by itself."
}

/** The line of the item's own page, with the time of the take where the service says it. */
export function timedWayLine(answer: Answer): string | null {
  const { to, delivery, takenAt } = answer
  if (followed(answer) || !to || delivery !== "confirmed" || takenAt === undefined) return wayLine(answer)
  return takenAt ? `Taken by ${to}, ${stamp(takenAt)}` : `Taken by ${to}, time not known`
}
