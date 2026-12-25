# The fleet's share of a computer

Each computer states the highest share of processor, memory and processes the fleet may take. The host profile is the only place with these numbers; `agent.slice` of the fleet user enforces them and placement reads them.

## Profile keys

The host profile (`configuration/hosts/<host>.toml` in the site's checkout) takes one optional table. A missing key means no limit. An unknown key or a wrong value refuses the whole profile and names the key.

| Key | Meaning | Slice property |
|---|---|---|
| `cpu_percent` | percent of all threads of the host, 1 to 100 | `CPUQuota` |
| `allowed_cpus` | an array of integers, the core numbers, such as `[0, 1, 2, 3]`; each below the profile's thread count | `AllowedCPUs` |
| `memory_high_mb` | memory above which the kernel slows and reclaims | `MemoryHigh` |
| `memory_max_mb` | memory above which the kernel kills | `MemoryMax` |
| `tasks_max` | processes and threads | `TasksMax` |

A profile with the table also gives the slice `CPUWeight=50`, so other work of the computer goes first when both want the processor.

## The slice and what lands in it

`plangraph host-sync` renders the table into `~/.config/systemd/user/agent.slice.d/90-plangraph-host-profile.conf`, removes the file when the table is gone and reports a changed file as drift. No root step is involved.

`agent.slice` holds `agent-runs.slice` (runs and review seats) and `agent-tests.slice` (builds, checks and tests). Scoped runs and seats name one of the two. With a share in the profile, the worker services name `agent.slice`, so what they start themselves is inside too, and a build or test started from a shell through `plangraph` moves into a scope under `agent-tests.slice`. Where the user manager refuses that move, a line on stderr says so and the work goes on. A session a person starts and attends is not moved.

## Priority class

The run card field `priority_class` chooses the weight of the run's scope inside the slice: `low` 100, `normal` 200, `high` 400. A card without the field, or with another value, gets 100.

## Refusals

- A run start is refused while the slice has as many processes as `tasks_max`, or while its used memory without reclaimable file cache plus the run's reservation exceeds `memory_high_mb` (else `memory_max_mb`). The spawner keeps a refused run record with the reason.
- Package placement does not choose a host whose share cannot take the reservation: the reservation exceeds its memory limit, or its load already fills the cores of `cpu_percent` and `allowed_cpus`. The reason names the fleet share.

## Read-back

`plangraph oversight run --check host.fleet_share` compares the drop-in and the live cgroup files of the slice with the profile of this computer. It runs hourly and names each property that differs. A slice that has no cgroup although its controllers are delegated is a finding too.

## A controller that is not delegated

The user manager may set a property only for a controller root delegated to it: `cpu` for `CPUQuota` and `CPUWeight`, `memory` for `MemoryHigh` and `MemoryMax`, `pids` for `TasksMax`, `cpuset` for `AllowedCPUs`. Where one is missing, the check names the property and the root step, and the other limits stay in force. The root step is a `Delegate=` line naming the controllers in a drop-in of `user@.service`, then `systemctl daemon-reload` and a new login.
