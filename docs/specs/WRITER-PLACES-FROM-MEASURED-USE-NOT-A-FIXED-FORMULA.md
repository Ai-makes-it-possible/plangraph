# Place writers by measured host headroom

plan_source: Supplied keeper digest and owner orders D-7362 and D-7363 (3), relayed 2026-12-21.
base commit: 1121cd96ab8169b5f2060d398bba54f26ec64fad
card SHA-256: 8371536baeee57cf28dcfeb6fcad9cd0ef47c332ac63837aafded300a5096418
tree SHA-256: cc2a13ec4d847d78537ba740a1401a9cee55225f72bf7e5e11c95c18e3bdb391
evidence_after_deploy: Record more than eight simultaneous writers on the designated workstation, including fresh inputs at each former cap boundary and the target's decision for each start.

## Objective

Remove every fixed writer capacity gate in one code PR and place writers by measured CPU load per core, available RAM and free space on the selected work filesystem.

## Decision sources

D-7363 (3) supersedes the earlier queue-length criterion, per-project and per-host caps, and hardware formula. The fixed gates are in `deploy/feeder/policy.toml::max_writers`, `rust/plangraph-cli/src/feeder/mod.rs::writer_limit`, `rust/plangraph-cli/src/feeder/capacity.rs::apply`, `rust/pg-spawnd/src/placement_admission.rs:158`, `rust/pg-spawnd/src/native_writer_policy.rs::hardware_writer_places` and `::limit`, and `rust/worker-core/src/slots/policy.rs::room_for` and `::writer_capacity`. The registry caps and validation in `rust/worker-core/src/hosts.rs::Caps` and `hosts/validate.rs` also need to change. Exclude writers from the counted portion of `max_runs` wherever it could indirectly cap writers or double-count them against another class. Keep non-writer quotas and authorization, host/role/health eligibility, keeper ownership, collision and disk-integrity checks.

For an otherwise eligible host, the shared Rust resource decision admits if all of these comparisons pass on a fresh sample from that host:

1. One-minute load divided by available logical cores is **strictly below** the host profile's `cpu_load_threshold`, narrowed by its optional `build_cpu_load_threshold` for build-heavy work. Require positive core count and finite, nonnegative load. Use `rust/worker-core/src/host_probe.rs::CpuHeadroom`. Record CPU PSI when supported as diagnostic evidence.
2. Linux `MemAvailable`, less existing unmaterialized memory promises and the new request's configured role reservation where those apply, is **at least** the host's memory floor (`hosts.rs::Caps.mem_floor_mb`). Compare in bytes after converting MiB values. A WSL host whose placement row specifies `memory_source=windows` must also report Windows free physical RAM **at or above** its profile's `windows_mem_floor_mb`. Keep the existing guest and Windows readings and sample provenance from `rust/plangraph-cli/src/feeder/windows_ram.rs` behind the common reader. For build-heavy work, compare effective RAM to the greater of the normal floor and the profile's optional `build_mem_floor_bytes`. Dell must configure that floor at **8 GB free**. Under that value, start no new build-heavy run there. Identify the host and workload through trusted config and typed launch intent, including build/test child commands. Keep the production alias and floor in site config.
3. Free bytes on the selected worktree filesystem and any distinct pinned build filesystem are each **at least** that drive's configured `min_free_gb` converted from GiB, combined with any existing configured disk-integrity floor on the same filesystem. Reuse the mount selection and measurements under `rust/worker-core/src/work_disks/placement.rs::placement_disk_with_policy` and resolve the effective floors once in the shared decision. Expose each applicable floor and its source. A full work disk cannot borrow free bytes from another mount.

Missing, invalid or stale required metrics or ambiguous config wait with an explicit reason. A full Cargo build queue parks only a build at its existing build lease boundary. A model turn takes no build slot and neither the queue length nor writer occupancy is a resource admission input. The former `max_writers` policy table must not double as the host allowlist. Take host eligibility from the trusted registry and its implement role.

## State and ownership

This PR owns the resource reader and decision in `pg_worker_core::admission`, including typed measurement, threshold provenance, short-lived promises and reason fields. Extend `admission/reading.rs::HostReading` and `admission/source.rs::ProbeCache`. Extract the common comparisons from `admission/decide.rs::resources` so the existing `pg-spawnd place` replay and production paths share the resource logic. Keep replay-only learned demand, PSI, swap, CPU hysteresis and queue policies out of production writer gating. It owns the production writer integration and the shared target-side pre-exec decision for build-heavy work. The existing target admission lock serializes a fresh sample, decision and provisional record publication. A failed launch or cancellation releases its promise. A crash is reconciled from the owner record and process identity before retry. Queue entries use the existing retry and expiry rules, keep their original wait age, and remeasure before proceeding. A preview makes no reservation and starts nothing.

Keep active/queued ownership and occupancy telemetry, including live model-turn counts, with no numeric place-total or percent-full gate. Read pre-change registry/profile fields and historical receipts compatibly during rollout. Ignore obsolete count fields at input, omit them from new output and remove them from public schemas and examples. Install the Rust decision on every participating target before turning off old dispatch. Mixed-version or incomplete capability evidence waits explicitly. Preserve all non-cap fixture assertions in Rust when retiring obsolete Python cap cases.

## Call paths

- `rust/plangraph-cli/src/feeder/runtime.rs::decide` and the facts-file entry use the same Rust resource decision. Update shipped TOML, readiness output, attempt accounting and live tests together. Keep quota, task and landing eligibility separate from resource admission. Re-sample for each start in a feeder pass. A prior observation never entitles a later start.
- `src/plangraph/spawner/seat_spawn.py::admit` and `overflow.py::native_spawn` currently enforce cap comparisons on preliminary local/remote selection and under the target `native-writer-admission` lock before registration. Replace those branches with the Rust command reached by the existing `native-writer-policy` adapter. Cover CLI, MCP, forwarded starts, queued retries, resume and the native supervisor's final start boundary. Use a shared delegation that can accept all workload types so the placement follow-up can switch the broader routes on the Rust side. Pass typed build intent before managed Cargo and fast-check execution, including the actual remote receiver. Route the native disk start guard through the same selected-drive decision. Retain owner, lane and retry behavior. Use only deletions and the delegating line at a converted Python call site under D-7207.
- `rust/pg-spawnd/src/placement_admission.rs::measure`, `rust/worker-core/src/host_idle.rs`, the native health report and oversight consumers publish measured readiness and live runs. Remove arithmetic and alerts based on slot counts or stale cap fields. Convert old `no_writer_place` consumers to include the deciding resource, measured value, configured threshold, timestamp and source. Treat missing samples explicitly. A durable wait event carries the run/item, host, workload, since/retry times and decision. Emit one at each actual defer or retry decision and link eventual admission to the same wait.
- This PR owns the Rust decision and writer selection/launch cutover. `PLACEMENT-READS-CPU-LOAD-AND-DISK-ON-THE-SPAWNER-PATH` follows it and adds fleet readiness transport and ranking for all managed spawner paths using that interface. `LE-WSL-PAGE-CACHE-STARVES-WINDOWS-FREE-MEMORY` owns guard activation and managed long-test entry-point wiring to that same pre-exec interface. Deliver both incidents' pre-start checks in the same deployment batch.

## Reuse

Reuse the existing `host_probe`, effective-memory promise accounting in `slots/policy.rs`, drive selection and target pinning, owner records and Cargo lease wait. Move the Windows sampling and freshness handling into the shared reader so feeder, target and test launch use one physical-memory source. Reuse the package-placement comparison semantics checked in `rust/worker-core/src/package_placement.rs::refusal` and have its spawner consumer delegate in the placement follow-up.

## Tests

- `native_writer_policy_admits_ninth_model_turn_with_one_build` drives a real Rust target admission with eight live model-turn writers and one build, old cap metadata and healthy inputs. Changing only historical occupancy, a full build queue or host hardware totals keeps the start eligible while the measured readings pass. A build requiring an occupied lease waits at the build boundary.
- `native_writer_policy_names_each_resource_refusal` drives load at the ceiling, guest RAM below its floor, Windows RAM below its floor, low space on the pinned mount and missing/stale observations. Assert factor, observed value, threshold, unit and provenance. Exact RAM and disk floor equality passes.
- `placement_spawn_rechecks_resources_before_target_registration` drives CLI/MCP/forwarded/queued and resume launch paths with optimistic origin facts and a failing target sample. Assert no start or provisional promise leaks, visible wait telemetry and one launch on recovery under concurrent retries.
- `placement_spawn_build_heavy_waits_below_eight_gb` verifies the configured Dell-equivalent fixture floor just below, at and above the boundary and a model turn under the build-heavy floor with normal headroom.
- `feeder_live_uses_shared_resource_decision_without_caps` verifies alias and role eligibility, remeasurement per start, recorded refusal factors and ignored historical count fields through a live feeder pass.
- `host_idle_capacity_and_slot_ledger_ignore_writer_counts` covers the former registry cap, aggregate cap and disabled-by-zero fields, while preserving seat/session limits and memory reservations.

## Non-goals

Keep provider quota eligibility, build-pool concurrency, lane ownership, priorities and unrelated role policies. Keep the site-local override outside the repository. Apply the Python freeze and retain the existing test guarantees.

## Acceptance

Run the card's checks sequentially. Repeat the fixed-cap search across config, code, fixtures, schemas, docs, generated views and skills, accounting for legacy read compatibility and historical references. Live evidence must show the workstation can run more than eight writers and identify each limiting resource in controlled boundary probes. After the PR lands and the measured path is witnessed, the driver removes the two site-local host-profile overrides identified in the 15 December incident from the trusted controller checkout. Preserve any still-needed build-pool and drive settings in the site's maintained config. The spec writer and implementation PR do not edit those local files.

## Open questions

- **Cap field.** Delete the cap and accept legacy values as inert during migration, or retain a separately named, opt-in hard safety ceiling with no per-host or project count default? Default: delete the field. A retained ceiling requires an explicit owner decision changing the measured-only contract.
- **Host thresholds.** Use the current package load baseline of 1.0, existing per-host guest RAM and drive floors, and the configured Windows floor where applicable, or have the owner supply a new per-host threshold table? Default: start from those existing defaults and require explicit site overrides for the Dell build-heavy RAM floor and the keeper build-load ceiling. Use 8,000,000,000 bytes for 8 GB, consistent with `deploy/feeder/policy.toml:1`. If the owner meant 8 GiB, use 8,589,934,592 bytes instead.
