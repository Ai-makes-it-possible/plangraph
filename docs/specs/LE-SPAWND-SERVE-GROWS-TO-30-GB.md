# LE-SPAWND-SERVE-GROWS-TO-30-GB

- plan_source. Keeper item `plangraph:LE-SPAWND-SERVE-GROWS-TO-30-GB`; the incident report and existing Rust memory fixture.
- base commit. c4fac016f53388403c4d5daf184d54ef59524558
- card SHA-256. 1325cbaeda1e6b81ea93144651302b9b687cbfed80d436f906358333d24fc75a
- tree SHA-256. e69bb0335240f009acdbf76713b991c54f6560853e6a1ca6ab71a4c8d60c5c44
- evidence_after_deploy. Record baseline and candidate dispatch traces and one production day of comparable split reviews, with pids linked only by redacted process instance identifiers.

## Objective

Bound live `pg-spawnd serve` RSS across repeated split review groups, report the process measurement, and recover an over-cap daemon only when quiescent. The brief reports anonymous RSS of 30,713,604 kB after 5 hours and 1 minute and groups of 1,485 and 4,179 parts. Those incident readings identify a workload to reproduce; the allocation source is open. PR #1432 already introduced a launch failure breaker, and PR #1435 added large review coverage. Sequence after PR #1449's relevant tranche and the verified owners of review-part, release and spawner-doc files. PRs #1493 and #1501 are already merged at this base. Serialize with OR-REGISTRY-RECONCILE-SUPERVISOR-RESTART.

## Decision sources

- D-7289 sets the cap from the measured steady-state memory of the serving `pg-spawnd` process. Use 1,000,000,000 bytes as the default and floor. Set `PG_SPAWND_RSS_CAP_BYTES` on the daemon service when the measured value is higher. Require an alarm above the configured cap. The orchestrator measures steady-state RSS from daemon health or `/proc/<pid>/status` outside the batch sandbox and records its source before enabling restart.
- On Linux read VmRSS in KiB and convert to bytes. Read VmHWM for the fixture high-water mark as in `rust/pg-spawnd/tests/review_part_memory.rs::rss`. Emit unavailable on platforms without an established process RSS reader. Only an available measurement can trigger a restart.
- Profile first on the production dispatch path, using the fixture workload and recording idle, per-group peak, settled RSS, failure class and process identity. Inspect shared ownership in `review_part_executor.rs::run`, `review_part_scope.rs::attach` and `review_split.rs::finish_group_seats` before committing a cause. The base test `large_split_daemon_reuses_one_prior_manifest` checks response size and prints memory readings without a daemon RSS bound.

## State and ownership

Use one process-local owner for transient group and patch data. Finished, refused, failed or disconnected requests release the same memory, retaining only durable manifest, receipt and attempt files required for resume. Stream a current part through its existing isolation carrier, including exact digest verification. Reopen only that part on retry. Protect same-manifest reattachment and deterministic proof.

The daemon owns the barrier between request admission and the idle check. For an over-cap sample the daemon takes exclusive admission, checks supervisor handles and durable run ownership, and verifies the exact process identity and the user service manager's failure-restart policy. It persists the old instance and RSS before exiting its own process under that policy. On a competing admission or ambiguous identity it defers and keeps reporting the alarm. Set `PG_SPAWND_RSS_RESTART=on` per host. Under rule 3.112 enable it on just one host until one idle restart is read back with a new process identity and healthy service.

## Call paths

- Use the real socket server (`serve.rs::SpawndServer::call_tool`) and normal review dispatch. Keep the cold manifest and retry state disk-owned, and drop work-local buffers before sending the final group result. Record the live metric and its source/availability on `tools.rs::dispatch` for `plangraph_agent_health`; a standalone reporting process cannot supply its own RSS as the daemon's.
- Extend `rust/plangraph-cli/src/oversight/checks/memory.rs::evaluate` to consume the local daemon's instance-bound observation and report threshold crossing. The configured user service manager replaces the process after the daemon's fenced idle decision. Oversight reads that observation without making a separate restart decision.

## Reuse

Use the existing private split MCP fixture, exact review group lock and launch failure breaker. Build with one private daemon instance, deterministic Git scope, fixture adapters and no external reviewer. Use the service manager through the existing restart policy.

## Tests

- Run the existing `review_part_memory` MCP fixture on a socket-capable host. Collect the 20-group workload evidence there, including launch failure, completion and resumption. Sample the same process before dispatch and after terminal and idle transitions. Record peak RSS, cap crossings, busy deferrals and the next group's retained state.
- `spawnd_rss_health_is_instance_bound`, `spawnd_rss_restart_defers_busy_or_replaced_daemon` and `spawnd_rss_oversight_ignores_stale_or_replaced_instances` exercise the local health and oversight paths with under-cap, equality, over-cap, unavailable sample, in-flight request and changed process identity fixtures. The base health response at `tools.rs::health_json` supplies no RSS or alarm.

## Non-goals

Changing review limits, terminating active writers, deleting durable review proofs, and changing host memory policy are outside the item.

## Acceptance

Run the card targets for the configured alarm and idle restart. The orchestrator records the steady-state reading and its source on a socket-capable host, compares the workload traces and reads back one idle restart before widening enablement.
