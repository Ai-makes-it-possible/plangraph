/** The words of a request for information about who reads it. */
import type { Answer } from "@/data/owner"
import { timedWayLine } from "@/lib/format"

/** The line of a request for information, which nothing sends to a session. */
export function requestLine(request: Answer, time?: (at: string) => string): string | null {
  if (request.delivery === "confirmed") return timedWayLine(request, time)
  return "The request is saved and waits until a session of the project reads it; nobody is told by itself."
}
