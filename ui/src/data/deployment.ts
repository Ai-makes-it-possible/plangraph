import { raw } from "./check"

const DISPOSITIONS = ["pending", "deployed", "nothing_to_deploy", "unknown"] as const
export type DeploymentStatus = (typeof DISPOSITIONS)[number]

export interface DeploymentCounts {
  done: number
  merged: number
  deployed: number
  nothing_to_deploy: number
  unknown: number
}

/** A missing or unreadable deployment disposition stays unknown. */
export function readDeploymentStatus(value: unknown): DeploymentStatus {
  return DISPOSITIONS.find((status) => status === value) ?? "unknown"
}

/** Only use complete totals whose four dispositions partition the done items. */
export function readDeploymentCounts(value: unknown): DeploymentCounts | null {
  const { done, merged, deployed, nothing_to_deploy, unknown } = raw(value)
  const count = (n: unknown): n is number => typeof n === "number" && Number.isSafeInteger(n) && n >= 0
  if (!count(done) || !count(merged) || !count(deployed) || !count(nothing_to_deploy) || !count(unknown)) return null
  return done === merged + deployed + nothing_to_deploy + unknown ? { done, merged, deployed, nothing_to_deploy, unknown } : null
}

/** Project totals of the plan this reader was given. */
export function readDeploymentProgress(value: unknown): Map<string, DeploymentCounts> {
  return new Map(Object.entries(raw(value)).flatMap(([project, entry]) => {
    const total = readDeploymentCounts(raw(entry).total)
    return total ? [[project, total]] : []
  }))
}
