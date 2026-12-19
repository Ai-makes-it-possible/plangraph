# LE-SPAWND-SERVE-GROWS-TO-30-GB

- plan_source. Keeper item `plangraph:LE-SPAWND-SERVE-GROWS-TO-30-GB`; the incident report and existing Rust memory fixture.
- base commit. c4fac016f53388403c4d5daf184d54ef59524558
- card SHA-256. 17905326f05a0c1531f44a0bee75b295677982c095a69c23dd7d53e67547fcd4
- tree SHA-256. 47b718dc1bb851e4fbb65c85c618af7b3d47ec28dad707f76d1dca076015fd5c
- evidence_after_deploy. Record baseline and candidate dispatch traces and one production day of comparable split reviews, with pids linked only by redacted process instance identifiers.

## Objective

Bound live `pg-spawnd serve` RSS across repeated split review groups, report the process measurement, and recover an over-cap daemon only when quiescent. The brief reports anonymous RSS of 30,713,604 kB after 5 hours and 1 minute and groups of 1,485 and 4,179 parts. Those incident readings identify a workload to reproduce; the allocation source is open. PR #1432 already introduced a launch failure breaker, and PR #1435 added large review coverage. Sequence after PR #1449's relevant tranche and the verified owners of review-part, release and spawner-doc files. PRs #1493 and #1501 are already merged at this base. Serialize with OR-REGISTRY-RECONCILE-SUPERVISOR-RESTART.

## Decision sources

- D-7289 sets the cap from the measured steady-state memory of the serving `pg-spawnd` process. Use 1,000,000,000 bytes as the floor and follow the measured value above that. Require an alarm above the cap. No serving instance was visible in the batch seat's process inventory, and the isolated baseline daemon was refused a Unix socket bind. Capture the steady-state value and its source from daemon health or `/proc/<pid>/status` on a host that can run the fixture before enabling the action.
- On Linux read VmRSS in KiB and convert to bytes. Read VmHWM for the fixture high-water mark as in `rust/pg-spawnd/tests/review_part_memory.rs::rss`. Emit unavailable on platforms without an established process RSS reader. Only an available measurement can trigger a restart.
- Profile first on the production dispatch path, using the fixture workload and recording idle, per-group peak, settled RSS, failure class and process identity. Inspect shared ownership in `review_part_executor.rs::run`, `review_part_scope.rs::attach` and `review_split.rs::finish_group_seats` before committing a cause. The base test `large_split_daemon_reuses_one_prior_manifest` checks response size and prints memory readings without a daemon RSS bound.

## State and ownership

Use one process-local owner for transient group and patch data. Finished, refused, failed or disconnected requests release the same memory, retaining only durable manifest, receipt and attempt files required for resume. Stream a current part through its existing isolation carrier, including exact digest verification. Reopen only that part on retry. Protect same-manifest reattachment and deterministic proof.

The daemon owns the barrier between request admission and the idle check. Under D-7289 oversight asks the existing restart manager to restart the same instance only after it has stopped accepting work and proved zero in-flight requests and supervised jobs. On a competing admission or ambiguous identity defer and keep reporting the alarm. Use the existing busy check in `host_sync_release/restart_plan.rs::apply` as a second guard and record outcome, current process age and RSS. Enable automatic restart per host. Under rule 3.112 enable it on just one host until one idle restart is read back with a new process identity and healthy service.

## Call paths

- Use the real socket server (`serve.rs::SpawndServer::call_tool`) and normal review dispatch. Keep the cold manifest and retry state disk-owned, and drop work-local buffers before sending the final group result. Record the live metric and its source/availability on `tools.rs::dispatch` for `plangraph_agent_health`; a standalone reporting process cannot supply its own RSS as the daemon's.
- Extend `rust/plangraph-cli/src/oversight/checks/memory.rs::evaluate` to consume the same daemon observation and report threshold crossing. Before implementing the action, confirm the owner that can accept quiesce and drain the production service. The base oversight check reads host memory/top processes and is not a daemon restart owner.

## Reuse

Use the existing private split MCP fixture, exact review group lock and launch failure breaker. Build with one private daemon instance, deterministic Git scope, fixture adapters and no external reviewer. Use the service manager through the existing restart policy.

## Tests

- `serve_repeated_split_reviews_stay_below_rss_cap` extends the real MCP fixture with the 20-group workload from the brief, including launch failure, completion and resumption. Sample the same process before each dispatch and at terminal/idle completion, use peak RSS for the cap, and assert the next group has no retained state from the completed one. Keep the existing proof and response-size assertions. Establish the specific base failure with a capture before implementation.
- `spawnd_rss_health_is_instance_bound` and `spawnd_rss_restart_defers_busy_or_replaced_daemon` exercise the health/oversight command paths with under-cap, equality, over-cap, unavailable sample, in-flight request, and changed PID identity fixtures. The base health response at `tools.rs::health_json` supplies no RSS or alarm and base oversight has no daemon-scoped idle action.

## Non-goals

Changing review limits, terminating active writers, deleting durable review proofs, and changing host memory policy are outside the item.

## Acceptance

Record the steady-state reading and its source, then profile the base and close the write set around the measured retention path and actual quiesce door. Run the card targets and compare matched live evidence before selecting the first host for explicit enablement. Read back one idle restart before widening enablement.
