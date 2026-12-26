import { Maximize } from "lucide-react"
import type { RefObject } from "react"
import { Button } from "@/components/ui/button"

/** Stands beside the graph, so that it covers no box. */
export function FitButton({ fit }: { fit: RefObject<(() => void) | null> }) {
  return (
    <Button variant="outline" size="icon-lg" title="Fit the graph" aria-label="Fit the graph" onClick={() => fit.current?.()}>
      <Maximize />
    </Button>
  )
}
