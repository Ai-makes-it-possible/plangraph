# HOST-LOAD-TELEMETRY

plan_source: Accepted pipeline plan v1.1, A13 (§12). Proposed keeper key.

base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430 (main, D-7251)

card SHA-256: ca7869cc09b89f5e6ef2c5779475d08b6aedbf8cb4c7faa64b58d492c4b26e24

tree SHA-256: 48c726826098383b91aeedaa4a6365e3543ad868379fc9532d06dcc831b12fb8

evidence_after_deploy: Collect each available OS source over the installed oversight interval, replay the protected churn capture if supplied, and attach sample coverage, group CPU, process rate and restart deltas.

## Objective

Surface per-host process creation rates, CPU by program group and restarting units in the existing oversight pass.

## Decision sources

- Accepted plan §12 A13 adds three host load facts to the T1 telemetry group. Plan §1 B19 and M2/M2-ws give different host/time samples. Treat the observed build load and process creation burst as separate OS scopes, not as attribution to the spawner. Track each registered host and OS scope by canonical registry ID; Windows host and a Linux guest on it carry distinct samples. The plan's question 6.3 and D-p authorize crash dumps only. Accept an already enabled, approved process-start event source when available. Coverage is explicitly unknown otherwise.
- On Linux, read `/proc/stat` twice on successive scheduled passes. Its `processes` delta is a kernel task-creation rate, with source/semantics recorded explicitly. If a separate authorized process-only event source is available, expose its rate as a distinct field. On Windows select `PLANGRAPH_HOST_LOAD_PROCESS_SOURCE` from `off` (default), `security` or `sysmon` in trusted host configuration. The latter values read existing process-start events (Security 4688 or Sysmon 1 respectively) only where already enabled and authorized. Use successful replay/read of that channel, counting unique monotonically advanced event IDs within the observation window. For drop, reset, disabled auditing or access denied emit null plus a coverage reason. A process listing count does not measure creations.
- CPU uses delta of cumulative per-process user+system CPU between samples, identifying a process by PID and start counter. Read Linux process stat and Windows process CPU/start properties via the existing host command timeout path (`rust/worker-core/src/host_command.rs::output`). Report CPU seconds and equivalent percentage of one logical CPU by normalized executable group (Rust build, shell, Python, OpenCode, other, unattributed), with incomplete coverage when a short-lived process cannot be counted. Host aggregate CPU has its own denominator. Store no arguments, command lines or private paths.
- On Linux report systemd unit restart deltas from per-unit monotonic restart counters; on Windows count provable SCM service restart transitions from the authorized System log. Label unsupported unit types and incomplete histories. A restart is not inferred from a failed launch or new PID alone.

## State and ownership

The local existing oversight runner owns one versioned baseline per host and OS scope. State carries monotonic interval/boot identity, cumulative task count, bounded process CPU identities, restart counters or event cursor and per-field coverage. Persist in `oversight::runner`'s existing atomic checkpoint, advancing a source cursor only for a complete read. First sample, reboot, reset and gaps rebase the affected counter with a named unknown reason. A partial failure keeps valid facts from other sources and never resolves a prior finding based on absent data. Retries converge on the same host, OS and interval. Redact executable names through fixed groups and unit names through a trusted `PLANGRAPH_HOST_LOAD_UNITS` allowlist of unit or service names. Unconfigured unit coverage is unknown.

## Call paths

Add a `host.load` read-only check in `plangraph oversight run --due` and `run --check host.load`, reusing the normal periodic local worker; set the check period to 60 seconds under the existing oversight runner, with no inner polling loop. Bound per-sample work to a single counter read and one bounded process and unit enumeration per source, under the existing check timeout. Emit bounded, sanitized sample rows in the existing run report alongside the check checkpoint, and deduplicate warnings for observed restart bursts (at least three restarts of one unit in two covered consecutive windows) or repeated churn (at least twenty process-only creations/sec for two covered consecutive windows from the same source). Keep metrics for all samples regardless of alert and show unattributed CPU. When only Linux task counts are available, report a separately labeled task-churn warning with the same threshold and window. Separate fields for Linux tasks and process-only events preserve comparability. Use the existing blind/coverage path where a whole sample is unavailable. The T1 offline landing trace can ship with this check using existing bundle inputs.

## Reuse

Extend `rust/plangraph-cli/src/oversight/checks/mod.rs::evaluate` and `oversight/runner.rs::run_checks` for schedule, output and baseline. Reuse `rust/worker-core/src/host_probe.rs` for trusted host identity and clock conventions, and `host_command` for bounded OS queries. Use `oversight/inbox.rs::observe_with_coverage` for finding delivery and acknowledgements. Existing host probe reads capacity and pressure. It supplies no process-creation or per-program CPU history, so add one shared sampler with synthetic OS inputs.

## Tests

- `host_load_distinguishes_cpu_workload_from_process_churn` drives the public oversight runner with Linux and Windows synthetic samples, including separate guest/host windows. Verify numeric rates, per-group CPU and per-unit restart counts, and that only covered repeat churn/restarts yield deduplicated findings for the correct host scope.
- `host_load_recovers_baseline_after_reboot_and_event_gap` drives the same entry point after PID reuse, counter rollback, cursor wrap, first sample and restart. Missing or unauthorized creation source reports unknown. Verify baseline persistence and that blind input never clears a finding.
- `host_load_never_exports_command_line_or_full_path` drives the shared sampler and inspects a check report with synthetic private sentinels. Verify bounded capture, fixed grouping and coverage for short-lived CPU. Ensure existing oversight configuration and other check registrations still load.

## Non-goals

Retain placement and admission policies. Keep audit configuration and any new privileged event subscription under the existing operator decision boundary.

## Acceptance

Run the focused Rust targets in the card. Replay the controlled readings and verify the host and guest samples differ, per-source coverage is explicit, and the installed oversight path carries the statistics and findable restart/churn signals.

The card and tree name the complete implementation write set. Add source-to-doc mappings for the new Rust paths. The implementation uses synthetic fixtures. A protected replay bundle remains outside the repository. Any protected gate-path edit requires `Gate-Edit: D-7247`.

Ship with: LAND-BUILD-TO-GREEN-TIMELINE
