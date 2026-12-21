# LE-REVIEW-RUN-SILENT-PAST-STALL-MIN-NOT-ENDED

- plan_source. Supplied sb12-1102 digest for plangraph:LE-REVIEW-RUN-SILENT-PAST-STALL-MIN-NOT-ENDED, 2026-12-21 12:33 UTC. SHA-256 of the embedded contract sections 8dda7ed5219461b0d02f94eba446b3d5f8241e6ff22cbba673d8253e7214dbc4.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. ab42c959b049489137c61744c248b8fd6b707ba920bbbc0efe7aab3b9a17885c
- tree SHA-256. 5f4c8e921706c910a6513fbcf749e0b8862d55bf50eedd0628b64bd5c3c1472a
- evidence_after_deploy. Observe a week of review run records with zero running attempts past their admitted silence limit, accounting for sampling lag.

## Objective

Stop an inactive review attempt at its admitted stall threshold and advance eligible routing after group cleanup.

## Decision sources

D-6722 uses the admitted effective silence budget. Port `src/plangraph/spawner/run_watchdog_limits.py::thresholds` to a shared Rust policy. Preserve precedence and validation: review default 20 minutes, existing named-leg minimums, measured role/card-class p90 widening, then a valid explicit card value overriding the result. Preserve writer/default output fields, legacy environment handling and the separation between stall, first-output and hard wall. `rust/worker-core/src/review_leg_limits.rs::for_leg` and the catalog continue to own changed-line and wall ceilings. A malformed budget refuses before the child exists.

## State and ownership

Each attempt owns its activity clock, current limits and one stop reason. Persist timing and leg in the attempt before replacement. On stall, use the existing TERM/KILL and verification path. If cleanup fails, retain the stronger failure and protect the checkout and slot. Cancellation wins over replacement. The logical run can continue with another leg and preserves the stalled attempt. Keep the recorded attempted leg and enforce the threshold at the owner, including remote workers. Read back owner-side activity before treating a controller snapshot as stale.

Rebase after the seat-lease lifecycle work and use its release seam. The refusal path described by LE-REVIEW-RUN-ENDED-BY-THE-PROVIDER-CONTENT-FILTER-READ-AS-NO-VERDICT retains terminal ownership when both signals are present and the provider refusal has already been confirmed.

## Call paths

- E1. In `rust/pg-spawnd/src/runs.rs::start_prepared` compute the effective policy after selecting the actual leg, including the receiving worker's configured measured table. Persist a positive checked integer `stall_budget_ms` on the attempt before starting the monitor. Build that same metadata on the part and retry launch paths, with a fresh calculation for the replacement leg. `rust/worker-core/src/run/review_silence.rs` loads the prepared attempt field, and the monitor sets a monotonic inactivity deadline based on existing capture activity. On stall, persist the attempt reason, terminate the owned group with its existing TERM/KILL path, and advance the route only if allowed after successful cleanup. Expose a JSON limits verb from the Rust CLI. Replace the migrated Python threshold policy with deletions and the one-line call to that command. This keeps legacy launch and collector calls on the same limits policy during the cutover.

## Reuse

Use `rust/worker-core/src/run/review_silence.rs::wall_timeout` and the monitor's existing checked termination pattern as the implementation boundary. Preserve Python watchdog defaults as a compatibility input. The caller waits for authoritative run completion through the maintained CLI. The old external hand script’s wait switch is an attended rollout step.

## Tests

- X1. E1, changed. cargo target review_stall_budget::silent_review_group_is_reaped_then_route_advances. Asserts B1's observable outcome. File `rust/pg-spawnd/tests/review_stall_budget.rs` (new). Use a scaled explicit card duration with a leg that emits once then leaves a quiet child ignoring TERM. Assert the exact persisted budget, stalled evidence, and that the group is empty before replacement. Verify the active-output control and the replacement leg's newly calculated budget. Exercise default, leg override, p90 widening, explicit override and invalid input through both the Rust policy and its legacy caller.

## Non-goals

The first-output guard and tests' own timeouts remain separately enforced. Keep the landed native Codex cleanup.

The one-line Python delegation is the only added Python line in the implementation scope. Keep the legacy collector and writer deadline behavior on the same Rust policy result.

## Open questions

- Q1. Which observed output resets stall time? A. The activity already recognized by shared capture on stdout and stderr. B. Only structured harness progress. Default A to match last_activity semantics, subject to preserving the independent wall limit.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A quiet attempt exceeding its exact card threshold is recorded stalled, its child group is empty and the next admitted leg is tried. | X1 |
| I1 | E1 | The operator can inspect the recorded check against the deployed contract. | judged: deployment evidence / Observe a week of review run records with zero running attempts past their admitted silence limit, accounting for sampling lag. / Save the run or observed interval receipt with the item. |

Run the card's exact named checks and require each target to report one passing test per invocation. Record the run output in close evidence. Update the mapped documentation and item changelog fragment, and record the covered capability when the card includes its registry.

For each new source pattern, `docs-map.d/<fragment>.map` denotes the canonical path computed by `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. Expand this placeholder to real paths on the implementation card before dispatch. Map `rust/pg-spawnd/tests/review_stall_budget.rs`, `rust/worker-core/src/watchdog_limits.rs` to `docs/SPAWNER.md` through this card's spawner-area fragment.

Use the scoped documentation fragments listed in the card. For any other mapped page already near or over its budget, replace the relevant prose in place within its verified budget. Keep shared documentation edits out of parallel implementation branches.
