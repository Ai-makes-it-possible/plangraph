import { list, need, num, raw, str } from "./check"

export interface Agent {
  name: string | null
  runtime: string | null
  role: string | null
  model: string | null
  item: string | null
  project: string | null
  state: string | null
  ageS: number | null
}

export interface AgentHost {
  host: string
  readable: boolean
  reason: string | null
  collectedAt: string | null
  failedSources: { source: string; reason: string | null }[]
  agents: Agent[]
}

export interface AgentsFile {
  generatedAt: string | null
  hosts: AgentHost[]
}

export function readAgents(value: unknown): AgentsFile {
  const file = need(value, "hosts")
  return {
    generatedAt: str(file.generated_at),
    hosts: list(file.hosts)
      .map(raw)
      .flatMap((h) => {
        const host = str(h.host)
        if (!host) return []
        return {
          host,
          readable: h.readable === true,
          reason: str(h.reason),
          collectedAt: str(h.collected_at),
          failedSources: list(h.failed_sources)
            .map(raw)
            .flatMap((f) => {
              const source = str(f.source)
              return source ? { source, reason: str(f.reason) } : []
            }),
          agents: list(h.agents)
            .map(raw)
            .map((a) => ({
              name: str(a.name),
              runtime: str(a.runtime),
              role: str(a.role),
              model: str(a.model),
              item: str(a.item),
              project: str(a.project),
              state: str(a.state),
              ageS: num(a.age_s),
            })),
        }
      }),
  }
}
