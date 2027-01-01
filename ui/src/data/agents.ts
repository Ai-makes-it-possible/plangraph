import { isRaw, need, num, raw, str, table, type Raw } from "./check"

export interface Agent {
  name: string | null
  runtime: string | null
  role: string | null
  model: string | null
  item: string | null
  project: string | null
  state: string | null
  ageS: number | null
  /** Who started it: "hand", "spawner" or "claude". */
  startedBy: string | null
  /** The last name of the folder it works in. */
  folder: string | null
  /** Seconds since its last sign of life, as of the data. */
  signS: number | null
  /** Silent for longer than the watchdog allows its role. */
  quiet: boolean
  /** Tells two agents of one name apart. */
  id: string | null
  /** The name of the agent that started it, and its id where the collector saw it. */
  parent: string | null
  parentId: string | null
  /** A code for what it waits for. */
  wait: string | null
}

/** A null number was not measured. */
export interface Amount {
  used: number | null
  allowed: number | null
  total: number | null
}

export interface Resources {
  cores: Amount
  memoryGb: Amount
  diskGb: Amount
  places: Amount
}

export interface Disk {
  index?: number
  name: string
  usedGb: number | null
  freeGb: number | null
  totalGb: number | null
  /** GiB reserved by the drive profile. */
  limitGb: number | null
  backingDrive: string | null
  backingUnknown: boolean
  usableFreeGb: number | null
  profiled: boolean
  /** Admission writes its work there. */
  watched: boolean
  /** The profile keeps this drive out of use, for this reason. */
  notUsed?: string | null
  reason: string | null
}

export interface AgentHost {
  host: string
  /** The name of the host in the fleet part of the plan. */
  hostId: string | null
  readable: boolean
  reason: string | null
  collectedAt: string | null
  lastContactAt: string | null
  resources: Resources | null
  /** The drive, as `D:`, that limits the disk of a computer whose Linux runs inside Windows. */
  limitedByDrive: string | null
  failedSources: { source: string; reason: string | null }[]
  /** Null where the computer has not listed them. */
  disks: Disk[] | null
  /** Null where the file says that they are not known. */
  agents: Agent[] | null
}

export interface AgentsFile {
  generatedAt: string | null
  hosts: AgentHost[]
  /** Entries that are skipped because they cannot be used. */
  unreadable: number
}

const measured = (value: unknown) => {
  const n = num(value)
  return n === null || n < 0 ? null : n
}

const amount = (value: unknown): Amount => {
  const a = raw(value)
  return { used: measured(a.used), allowed: measured(a.allowed), total: measured(a.total) }
}

function resources(value: unknown): Resources | null {
  if (!isRaw(value)) return null
  return { cores: amount(value.cores), memoryGb: amount(value.memory_gb), diskGb: amount(value.disk_gb), places: amount(value.places) }
}

/** Read the agent inventory, including disk rows from collectors without drive limits. */
export function readAgents(value: unknown): AgentsFile {
  const file = need(value, "hosts")
  let unreadable = 0
  const entries = <T>(value: unknown, read: (entry: Raw, index: number) => T | null): T[] =>
    table(value).flatMap((entry, index) => {
      const found = isRaw(entry) ? read(entry, index) : null
      if (found === null) unreadable++
      return found === null ? [] : [found]
    })
  const hosts = entries(file.hosts, (h): AgentHost | null => {
    const host = str(h.host)
    if (!host) return null
    return {
      host,
      hostId: str(h.host_id),
      readable: h.readable === true,
      reason: str(h.reason),
      collectedAt: str(h.collected_at),
      lastContactAt: str(h.last_contact_at),
      resources: resources(h.resources),
      limitedByDrive: /^[A-Z]:$/.test(str(h.limited_by_drive) ?? "") ? str(h.limited_by_drive) : null,
      failedSources: entries(h.failed_sources, (f) => {
        const source = str(f.source)
        return source ? { source, reason: str(f.reason) } : null
      }),
      disks: Array.isArray(h.disks)
        ? entries(h.disks, (d, index) => {
            const name = str(d.name)
            const numbers = { usedGb: measured(d.used_gb), freeGb: measured(d.free_gb), totalGb: measured(d.total_gb) }
            const drive = str(d.backing_drive)
            return name ? { name, index, ...numbers, watched: d.watched === true, notUsed: str(d.not_used), reason: str(d.reason), profiled: d.profiled === true,
              limitGb: measured(d.limit_gb), usableFreeGb: measured(d.usable_free_gb),
              backingDrive: drive && /^[A-Z]:$/.test(drive) ? drive : null, backingUnknown: d.backing_unknown === true } : null
          })
        : null,
      agents:
        h.agents === null
          ? null
          : entries(h.agents, (a) => ({
              name: str(a.name),
              runtime: str(a.runtime),
              role: str(a.role),
              model: str(a.model),
              item: str(a.item),
              project: str(a.project),
              state: str(a.state),
              ageS: measured(a.age_s),
              startedBy: str(a.started_by),
              folder: str(a.folder),
              signS: measured(a.sign_s),
              quiet: a.quiet === true,
              id: str(a.id),
              parent: str(a.parent),
              parentId: str(a.parent_id),
              wait: str(a.wait),
            })),
    }
  })
  return { generatedAt: str(file.generated_at), hosts, unreadable }
}
