import { BaseEdge, type Edge, type EdgeProps } from "@xyflow/react"
import { memo } from "react"

/** `gain` is added by the arrow's weight. */
export const TONE = {
  rest: { color: "var(--edge)", opacity: 0.11, gain: 0.5 },
  faded: { color: "var(--edge)", opacity: 0.05, gain: 0.05 },
  active: { color: "var(--edge-active)", opacity: 1, gain: 0 },
}

export type FlowEdgeType = Edge<{ path: string; width: number; opacity: number; tone: keyof typeof TONE; count: number }, "flow">

export const FlowEdge = memo(function FlowEdge({ id, source, target, data, markerEnd }: EdgeProps<FlowEdgeType>) {
  if (!data) return null
  const { color } = TONE[data.tone]
  return (
    <g className="flow-edge" data-testid="link" data-source={source} data-target={target} data-count={data.count} data-tone={data.tone}>
      <BaseEdge
        id={id}
        path={data.path}
        markerEnd={markerEnd}
        interactionWidth={0}
        style={{ stroke: color, strokeWidth: data.width, strokeOpacity: data.opacity }}
      />
    </g>
  )
})
