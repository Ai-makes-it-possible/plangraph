import { Canvas, nodeTypesOf, type CanvasProps } from "./Canvas"
import { PHASE_VIEWS } from "./nodes"

const nodeTypes = nodeTypesOf(PHASE_VIEWS)

/** The graph of the groups and phases of a project. */
export function GroupCanvas(props: Omit<CanvasProps, "nodeTypes">) {
  return <Canvas {...props} nodeTypes={nodeTypes} />
}
