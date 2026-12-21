# LE-REVIEW-RUN-SILENT-PAST-STALL-MIN-NOT-ENDED

- plan_source. Supplied sb12-1102 digest for plangraph:LE-REVIEW-RUN-SILENT-PAST-STALL-MIN-NOT-ENDED, 2026-12-21 12:33 UTC. SHA-256 of the embedded contract sections eb35d404a21b6ae5d421e3d1fb877512e631b3c113edf85e9b81954b496e7d09.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 731c12bda47aa5f6a6049117d8fdca03af75e0458cd416c36ee7befb574b8042
- tree SHA-256. 1e5ab5584c7590726830c4059d5d98bfa528bffbdeead3dd21d2883739947b37
- evidence_after_deploy. Observe a week of review run records with zero running attempts past their admitted silence limit, accounting for sampling lag.

## Objective

Stop an inactive review attempt at its admitted stall threshold and advance eligible routing after group cleanup.

## Decision sources

D-6722 uses the admitted effective silence budget. The unchanged `src/plangraph/spawner/run_watchdog_limits.py::thresholds` remains the compatibility authority for existing configured values. Read its effective limits once at prepared-attempt admission through the Rust lookup, with the actual role and selected leg. This preserves the review default, named-leg minimums, measured p90 widening and explicit card override, with the same input validation. `rust/worker-core/src/review_leg_limits.rs::for_leg` and the catalog remain the authority for changed-line and wall ceilings. A malformed budget refuses before the child exists. Stall detection, termination ordering and eligible retry are owned by Rust.

## State and ownership

Each attempt owns its activity clock, current limits and one stop reason. Persist timing and leg in the attempt before replacement. On stall, use the existing TERM/KILL and verification path. If cleanup fails, retain the stronger failure and protect the checkout and slot. Cancellation wins over replacement. The logical run can continue with another leg and preserves the stalled attempt. Keep the recorded attempted leg and enforce the threshold at the owner, including remote workers. Read back owner-side activity before treating a controller snapshot as stale.

Rebase after the seat-lease lifecycle work and use its release seam. The refusal path described by LE-REVIEW-RUN-ENDED-BY-THE-PROVIDER-CONTENT-FILTER-READ-AS-NO-VERDICT retains terminal ownership when both signals are present and the provider refusal has already been confirmed.

## Call paths

- E1. In `rust/pg-spawnd/src/runs.rs::start_prepared`, request the validated budget after selecting the actual leg, using the receiving worker's deployed configuration and a bounded child at `rust/worker-core/src/host_command.rs::capture`. Persist a positive checked integer stall_budget_ms on the attempt before starting the monitor. Build the same metadata on part and retry paths and recalculate for each replacement leg. `rust/worker-core/src/run/review_silence.rs` loads the prepared attempt field, and the monitor uses its monotonic activity deadline. On stall, persist the attempt outcome, terminate the owned group and advance only after successful cleanup under the existing route policy.

- E2. Add the Rust watchdog-limits adapter in the existing plangraph executable and register it at `rust/plangraph-cli/src/port_commands.rs`. Read a bounded JSON request on stdin. Invoke the existing thresholds callable via the CLI's embedded Python, using typed arguments and the trusted installed spawner source. No new Python text is evaluated or installed. Extract the effective budget from the existing dictionary. Match the original SpawnRefused class from `src/plangraph/routing_errors.py` at the Rust boundary and emit a bounded structured refusal with exit 2 and the original reason. Interpreter, transport and malformed-result faults are infrastructure failures, never a zero budget or a generic policy refusal. The bounded pg-spawnd adapter in `rust/pg-spawnd/src/watchdog_limits.rs` maps the structured refusal to its existing spawner refusal record and records a distinct infrastructure outcome for launch failures. The unchanged Python service keeps calling thresholds directly, so its existing SpawnRefused and refused/exit-2 contract at `src/plangraph/spawner/service.py:398` remains intact. Refuse the prepared attempt before allocating a child on a bad request. Deploy the two Rust binaries together before routing uses the new budget lookup.

## Reuse

Use `rust/worker-core/src/run/review_silence.rs::wall_timeout` and the monitor's existing checked termination pattern. Follow the existing embedded-Python approach in `rust/plangraph-cli/src/apply_batch_dry_run/policy.rs` to import the existing callable and inspect its exception class. Use one read of effective limits and keep policy defaults in that callable until its eventual independent port. The Rust supervisor owns the use of the resulting budget and the transition to stalled. The caller waits for authoritative completion through the maintained CLI. The external hand script's wait switch stays an attended rollout step.

## Tests

- X1. E1, changed. cargo target review_stall_budget::silent_review_group_is_reaped_then_route_advances. Asserts B1's observable outcome. File `rust/pg-spawnd/tests/review_stall_budget.rs` (new). Use a scaled explicit card duration with a leg that emits once then leaves a quiet child ignoring TERM. Assert the exact persisted budget, stalled evidence, and that the group is empty before replacement. Verify the active-output control and the replacement leg's newly calculated budget. Exercise default, leg override, p90 widening and explicit override through the Rust supervisor.

- X2. E2, changed. cargo target watchdog_limits::legacy_watchdog_lookup_preserves_spawn_refusal. Asserts B2's observable outcome. File `rust/plangraph-cli/tests/watchdog_limits.rs` (new). Invoke the Rust lookup as a real subprocess and compare successful default, named-leg, p90 and explicit-limit cases against the unchanged callable. Check a malformed explicit max_min such as true yields a typed refusal with the exact old diagnostic and exit 2. The card also runs the unchanged invalid-cap pytest node at `tests/test_mimo_verdict_timeouts.py:259`, including bool and nonfinite values, as compatibility coverage. Check malformed adapter output and missing runtime separately as infrastructure failures.

## Non-goals

The first-output guard and tests' own timeouts remain separately enforced. Keep the landed native Codex cleanup.

Keep the Python threshold callable, collector and writer deadline behavior unchanged. Rust consumes the existing limits contract without a second copy of defaults or an exception translation in Python.

## Open questions

- Q1. Which observed output resets stall time? A. The activity already recognized by shared capture on stdout and stderr. B. Only structured harness progress. Default A to match last_activity semantics, subject to preserving the independent wall limit.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A quiet attempt exceeding its exact card threshold is recorded stalled, its child group is empty and the next admitted leg is tried. | X1 |
| B2 | E2 | Legacy limits and refusal semantics match the Rust policy. | X2 |
| I1 | E1 | The operator can inspect the recorded check against the deployed contract. | judged: deployment evidence / Observe a week of review run records with zero running attempts past their admitted silence limit, accounting for sampling lag. / Save the run or observed interval receipt with the item. |

Run the card's exact named checks and require each target to report one passing test per invocation. Record the run output in close evidence. Update the mapped documentation and item changelog fragment, and record the covered capability when the card includes its registry.

For each new source pattern, `docs-map.d/<fragment>.map` denotes the canonical path computed by `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. Expand this placeholder to real paths on the implementation card before dispatch. Map `rust/pg-spawnd/tests/review_stall_budget.rs`, `rust/plangraph-cli/src/watchdog_limits.rs`, `rust/pg-spawnd/src/watchdog_limits.rs`, `rust/plangraph-cli/tests/watchdog_limits.rs` to `docs/SPAWNER.md` through this card's spawner-area fragment.

Use the scoped documentation fragments listed in the card. For any other mapped page already near or over its budget, replace the relevant prose in place within its verified budget. Keep shared documentation edits out of parallel implementation branches.
