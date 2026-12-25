# A host's fleet share, enforced by one user slice

plan_source — Writer brief for plangraph:HOST-RESOURCE-LIMITS, second part. The first part (priority classes and `run.priority`) is on main.

base commit — `449f75c43`

card SHA-256 — `d8b635b428f3036fc2efc7e538ab4078bab2d159b5657c2d3a0f2af532ccf9c5`

tree SHA-256 — `bf7c10887c6090dc3a73f7408b250bbdf5036a3a26afa45adb31dee953cf9700`

evidence_after_deploy — On a host with a share: the slice's cgroup files equal the profile, a run and a build are members of the slice, the check passes, and a start on a full share is refused with its reason.

## Objective

Each computer states the highest share of processor, memory and processes the fleet may take. One systemd slice of the fleet user enforces it and placement reads the same numbers. This replaces core limits set by hand and the hand script that caps build memory.

## Decision sources

The brief fixes: no limit for a missing value, refusal by field name for a wrong one, real values only in site configuration, no root step, and a named property where delegation is missing.

## State and ownership

The numbers live only in `[fleet_share]` of the host profile (`rust/worker-core/src/host_profile.rs::HostProfile`). Keys: `cpu_percent` (1 to 100, of all threads), `allowed_cpus`, `memory_high_mb`, `memory_max_mb`, `tasks_max`.

The slice is `agent.slice`, already the parent of `agent-runs.slice` (`rust/worker-core/src/run/group.rs::RUNS_SLICE`) and `agent-tests.slice`. Host sync renders it as a drop-in of the user manager, beside the unit drop-ins it already writes (`rust/plangraph-cli/src/host_sync_profile.rs::apply`). A live start reads the slice's cgroup files, so it needs no copy of the numbers. No second store exists: `ScopeLimits` (`rust/worker-core/src/scope.rs`) and `RunLimits` stay per-run caps, and `cpu_load_threshold` stays the load gate.

## Call paths

- Runs and review seats: `run/group_unix.rs::scope_command`, already in `agent-runs.slice`, gains `CPUWeight`.
- Jail scopes (`scope.rs::wrap`), the spawn adapter scope (`rust/pg-spawnd/src/adapter_scope.rs::scope_spawn`) and the three priority services (`priority.rs::unit_properties`) name `agent-runs.slice`.
- Children of the daemons: the unit drop-ins of a profile with a share add `Slice=agent.slice`.
- Builds and checks from a shell: the verbs that call `priority::enter` in `rust/plangraph-cli/src/main.rs` move into `agent-tests.slice` when the slice drop-in exists.
- Class: a run card's `priority_class` (`low`, `normal`, `high`) sets the scope's `CPUWeight` to 100, 200 or 400. An absent or unknown class is `low`. `pg-spawnd/src/runs.rs` copies the field into the run record.
- Start: `run/supervisor.rs::Supervisor::start` refuses when the slice's working memory plus the default reservation exceeds its `memory.high` (else `memory.max`), or `pids.current` reaches `pids.max`.
- Placement: `package_placement.rs::refusal` refuses a host whose profile share cannot hold the reservation, or whose load reaches the share's cores.
- Read-back: oversight check `host.fleet_share` compares the slice's cgroup files with the profile.

## Reuse

The profile parser and its refusal form, the projection and rollback journal of host sync, `package_placement::Policy`, the `Launcher` seam and the oversight check registry are extended.

## Tests

`rust/worker-core/tests/fleet_share.rs` drives profile parsing, drop-in rendering, the launch argv, the supervisor start with a full temporary slice, the placement refusal and the read-back with a missing controller. Host sync and the check have tests beside them. All use temporary folders; none starts a unit.

## Non-goals

No root step, no delegation change, no live limit on this computer, no change to attended sessions, admission groups, cargo leases or disk hygiene.

## Acceptance

- A1: a profile with a share renders the properties; a wrong value is refused with its field name; a missing one renders nothing.
- A2: runs, review seats, builds and daemon children are placed in `agent.slice`.
- A3: a run's scope carries the weight of its class, `low` without one.
- A4: a start beyond the share is refused with the reason.
- A5: the check names a property that differs, and one the user manager cannot set together with the root step; the run goes on.

## Open questions

None.
