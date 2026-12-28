import { harbourGroups, harbourItems, item, plan, stamp } from "./fixtures.ts"

const computers = ["Alder", "Birch", "Hazel", "Maple"]
const runtime = ["claude", "codex", "agy", "opencode"]
const roles = ["writer", "review", "test", "build", "coordinate", null]
const subjects = ["Places and limits", "Models", "Time spans", "Who may write", "Computers", "Builds", "Page", "Routes", "Not in the list"]
const generated = stamp(60)
const today = Math.floor(Date.now() / 86_400_000) * 86400
const disks = ["Bench", "Drawer", "Tray", "Shelf", "Box"]

/** Four computers, forty agents, eighteen disk tracks and one thousand settings. */
export function webDesignFixture() {
  const wishes = [item("plangraph", "WISH-TIDE", "open", "BOX", ["harbour:SCREEN-1"], {
    title: "Show the tide window",
    description: 'Project: harbour\nHis words: "Show the tide window" (12-05)\nHe sees: A small tide chart.\nState 2031-01-05: A first draft is in work.',
    done_criteria: "Check: Open the tide chart. Or: his word.",
  }), item("harbour", "WISH-BOARD", "done", "BOX", [], { title: "Name the board" })]
  const projects = [item("quarry", "MEASURE-1", "open", null), item("paper", "FOLD-1", "open", null)]
  const inventory = computers.map((host, i) => ({
    host, readable: true, last_contact_at: generated, collected_at: generated,
    failed_sources: i === 2 ? [{ source: "sessions", reason: "timeout" }] : [],
    resources: { cores: { used: i + 1, allowed: 8, total: 12 }, memory_gb: { used: 9.5 + i, allowed: 12.2, total: 16 }, places: { used: 6, allowed: 9 } },
    disks: disks.slice(0, i < 2 ? 5 : 4).map((name, d) => ({ name, used_gb: 48 + d * 10, free_gb: 52 - d * 10, total_gb: 100, watched: d === 0 })),
    agents: Array.from({ length: 10 }, (_, j) => ({
      id: `run-${i}-${j}`, name: `bench-${i}-${j}`, runtime: runtime[j % runtime.length], model: `model-${j % 3 + 1}`,
      role: roles[j % roles.length], item: "harbour:SCREEN-1", project: "harbour", state: "running",
      age_s: (j + 1) * 600, wait: j === 2 ? "tests" : null, quiet: j === 8, sign_s: j === 8 ? 1800 : 60,
    })),
  }))
  const wave = (i: number, base: number, scale: number) => base + (Math.sin(i / 6) + Math.cos(i / 13)) * scale
  const history = inventory.map(({ host, disks }, index) => ({
    index, host, cpu: Array.from({ length: 96 }, (_, h) => h === 49 ? null : wave(h + index, 3, 1)),
    memory: Array.from({ length: 96 }, (_, h) => wave(h + index * 10, 9, 0.5)),
    disks: disks.map((_, d) => ({ index: d, values: Array.from({ length: 96 }, (_, h) => wave(h, 48 + d * 10, 3)) })),
  }))
  const measurements = [["cpu", "Processor load", "cores"], ["memory", "Memory used", "GiB"], ["disk", "Disk used", "GiB"], ["writers", "Writers at work", "agents"]] as const
  const hourly = measurements.map(([id, title, unit], kind) => ({
    id, title, unit, through: today + 12 * 3600, step: 3600, average: true, source: "Resource samples",
    missing: "Missing samples leave gaps.",
    series: inventory.flatMap(({ host, disks }, h) => (id === "disk" ? disks : [{ name: null }]).map(({ name }, d) => ({
      computer: host, label: name, values: Array.from({ length: 100 }, (_, i) => ({
        at: today + (i - 87) * 3600, value: Math.max(0, wave(i + h * 4, id === "disk" ? 40 + d * 10 : 3 + h, kind / 3)), samples: 10,
      })).filter((_, i) => i % 31 !== 10),
    }))),
  }))
  const settings = Array.from({ length: 1000 }, (_, i) => {
    const subject = subjects[i % subjects.length]!
    const host = `Sample ${i % 12 + 1}`
    const file = subject === "Computers" ? `configuration/hosts/${host}.toml` : "deploy/feeder/policy.toml"
    return {
      id: `${file}#limit_${i}`, subject, name: `Writer limit ${i + 1}`, value: String(i % 12 + 4),
      default: "4", running: String(i < 5 ? 3 : i % 12 + 4), file, line: 20 + i,
      in_force: i < 5 ? "no" : i % 5 === 0 ? "unknown" : "yes", hosts: host, projects: "all", answered_at: generated,
    }
  })
  return {
    "plan.json": plan([...harbourItems(), ...projects, ...wishes, item("plangraph", "OWNER-WISHES", "open", "BOX", wishes.map(({ key }) => key))]),
    "groups.json": harbourGroups,
    "agents.json": { generated_at: generated, hosts: inventory },
    "resource-history.json": { generated_at: generated, hosts: history },
    "project-progress.json": { findings: [{ project: "harbour", cause: "No writer session", since: Math.floor(Date.now() / 1000) - 3 * 3600 }], unread: [] },
    "settings.json": { generated_at: generated, settings },
    "telemetry.json": { today, charts: [...hourly, {
      id: "items", title: "Items done", unit: "items", through: today, source: "Daily plan observations",
      series: projects.map(({ project }, h) => ({ project, values: Array.from({ length: 25 }, (_, i) => ({
        at: today - i * 86400, value: Math.floor(wave(i, 7 + h, 2)), samples: 1,
      })) })),
    }] },
  }
}
