# Use load, RAM and work-disk headroom on the spawner path

plan_source: Supplied keeper digest, D-6967 and owner orders D-7362 and D-7363, 2026-12-21.
base commit: 1121cd96ab8169b5f2060d398bba54f26ec64fad
card SHA-256: a73abcf7dc9c6946f5311cf88c2d1173ad7d7b9a699cee884401867f0446e26f
tree SHA-256: 9e9f3cd656c1bce116ce84d644fbfe05406618a85c93be93294a65dbed508e23
evidence_after_deploy: Place three build-capable review seats away from a keeper/controller host whose measured load per core meets or exceeds its configured build threshold, and retain all candidate decisions with the run receipts.

## Objective

Use the same measured CPU, RAM and work-disk decision for every eligible local and remote host on managed spawner paths.

## Decision sources

D-6967 asks that intense work be load balanced. At the base, `src/plangraph/spawner/overflow.py::decide` and `seat_spawn.py::admit` resolve overflow and local admission. `host_ready_source.py::probe_host` already publishes available RAM and work-disk evidence and can obtain target tool results through its transport. `rust/worker-core/src/package_placement.rs::refusal` compares RAM, load and disk and `::ranked` currently prioritizes RAM. `rust/plangraph-cli/src/fast_check_fleet.rs::probe_capacity` demonstrates the bounded local/remote Rust probe and `fast_check_dispatch.rs::rejection` shows why that check alone does not cover this spawner path.

Use the typed observation, limit resolution and comparison code from `WRITER-PLACES-FROM-MEASURED-USE-NOT-A-FIXED-FORMULA`. Every readiness row carries target identity, sample timestamp and provenance, logical cores, one-minute load and load per core, CPU PSI when available, available RAM with Windows physical free RAM when applicable, and free bytes and floor for the selected filesystem(s). Publish each limit with its host config source and its applicable workload. The keeper/controller profile sets `build_cpu_load_threshold` strictly below its general `cpu_load_threshold`. Use structured host/workload policy and the current registry role, fallback and pin information.

Within the same eligibility and fallback tier, rank passing hosts by RAM headroom after the role reservation, then lower load per core, then greater work-disk headroom and stable host ID. An over-limit host remains in the evidence with the measured value and bound. Rank only hosts with valid and fresh required facts. A pinned or forwarded host still runs the live resource check.

## State and ownership

The writer-cap PR owns the reader, threshold semantics, writer start integration, target admission lock and shared wait record. This PR follows it and owns fleet readiness production and transport, ranking and routing of the broader spawner paths, including review seats. It consumes the same resource decision and target-side pre-exec guard. `LE-WSL-PAGE-CACHE-STARVES-WINDOWS-FREE-MEMORY` owns reclaim and generic managed long-test wiring. Readiness is advisory. Bind samples to the host, chosen filesystem and current policy. The execution host rechecks fresh facts before starting, queues or returns a typed refusal to the origin, and preserves an existing queue's times and identity on retry. Preview uses the same policy and performs zero allocations or launches.

## Call paths

- Publish the typed observation through a Rust `pg-spawnd probe` readiness mode on local and remote targets. Use the bounded local/SSH transport pattern and preserve the existing readiness record location and identity, route, trust and non-resource checks represented by `src/plangraph/spawner/host_ready_source.py::probe_host` and `host_ready.py`. Read the typed records in `rust/plangraph-cli/src/feeder/sources.rs`. Missing load, disk or RAM evidence produces an unavailable result on an upgraded consumer.
- Call Rust selection from the spawner CLI and MCP entry in `rust/pg-spawnd/src/placement.rs::spawn_adapter` and the shared admission interface introduced by the writer PR. Candidate and final target decisions apply to pinned, remote-first, local-first, fallback, forwarded and retry paths. Use the Rust seam installed by the writer PR. Treat the frozen Python callers as compatibility references and keep the old capacity tuple isolated from managed placement. If a managed launch or publisher still requires a Python port, keep that activation pending a Rust entry point. Use the shared measured decision for the local path as well.
- Make `rust/worker-core/src/package_placement.rs::refusal` delegate resource checks to the shared reader's decision for this spawner use. Retain typed package-specific eligibility and record retention. During staggered deployment older readiness rows defer or are refreshed through the existing bounded probe. They cannot pass with invented default readings.

## Reuse

Use `host_probe::CpuHeadroom`, the existing host probe transport and identity validation, disk role/pin resolution, readiness persistence and the package placement ranking path. Keep fast-check-specific execution and package selection lanes out of this PR beyond reuse of their existing interfaces.

## Tests

- `placement_spawn_prefers_lower_load_at_equal_ram` drives real spawner selection with equally eligible local and remote hosts and equal RAM. Verify lower load wins in both permutations and the receipt records the deciding facts.
- `placement_spawn_refuses_load_ceiling_and_work_disk_floor` exercises origin and target with load at and above the ceiling, disk just below and at the floor, a distinct build mount, and a missing/stale/wrong-host observation. Assert reasons, numbers, limits and sources. Prove that PSI absence does not hide a valid load reading.
- `placement_spawn_keeper_build_override_routes_review_seats` compares typed build and model-only requests on the same fixtures, including three consecutive review dispatches. Verify the lower build ceiling governs only applicable work and every admission has a receipt.
- `host_ready_publishes_local_and_remote_resource_provenance` drives both transports with the same Rust probe contract and ensures a pinned forwarded host rechecks optimistic readiness. Confirm dry run starts no child.

| Test file | File change | Test IDs and status |
| --- | --- | --- |
| `rust/pg-spawnd/tests/placement_resources.rs` | new | new `placement_spawn_prefers_lower_load_at_equal_ram`, `placement_spawn_refuses_load_ceiling_and_work_disk_floor`, `placement_spawn_keeper_build_override_routes_review_seats`, `host_ready_publishes_local_and_remote_resource_provenance` |

## Non-goals

Leave route authorization, non-resource eligibility, reservation semantics, provider selection and guard installation with their existing owners. Use the one resource reader from the writer-cap PR.

## Acceptance

Run the card's checks. Capture real review receipts after deployment on a controller whose load has naturally crossed its configured build ceiling. Show three alternative placements and retain candidate and target decisions, including disk and RAM readings.

Before dispatch, derive each docs-map filename from the exact source path in its tree row and resolve the placeholder in the executable card and matching tree (`CONTRIBUTING.md:517`). The public specs retain the descriptive placeholders. A placeholder is a planning reference and grants no write access.

## Open questions

- **Keeper build ceiling.** Adopt 0.7 load/core as the initial site-configured build ceiling, following `rust/plangraph-cli/src/fast_check_dispatch.rs`, or use a different owner-supplied value strictly below the host's ordinary ceiling? Default: 0.7 against the proposed ordinary baseline of 1.0. The effective limit and its config source travel in the observation.
