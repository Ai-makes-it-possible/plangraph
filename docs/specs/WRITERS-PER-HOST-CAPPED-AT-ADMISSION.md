# WRITERS-PER-HOST-CAPPED-AT-ADMISSION

plan_source: PLAN-pipeline-2026-12-17.v1.1.md, V2, §§2, 4, 7, 11 and 12; MAP2-plan-to-keeper.md, V2.
base commit: main (reference 9b942c361cfe597f91bce5c4d73be8ab06c5d430) with V1 and U1 available, or their dependency-closed pushed head under D-7251. Implement in the V2/V3 PR.
card SHA-256: 6b3a65e13e8a42eb09f30588e453d80027480b9ea5c5f8eb069c643d014b6966
tree SHA-256: 06c098ba9348d00598c5777a7981af6565ab780ad33d50c9edad4c259a2a11a8
evidence_after_deploy: Supply the private evidence bundle by argument, independently replay its bound inputs, and attach a scrubbed summary with data completeness and any refusals.

## Objective

Use the feeder to compare approved workstation writer limits 3, 5 and 8 against current capacity.

## Decision sources

- Accepted plan §4 V2, §6.2 and §6.5, §7, D-7251 and B19. Start from green main with V1 telemetry and U1's dispatcher execution-host and generation lookup for the shared V2/V3 outcome contract. If a predecessor is unlanded, stack on its pushed head containing both interfaces and require both predecessor passes before seating. Live feeder admission requires the owner's separate, recorded V2 grant and absolute p90 limit. Use the stricter of that limit and baseline p90 plus 10%.
- Use `deploy/feeder/policy.toml` and the private site policy passed to `feeder/runtime.rs::load_policy` for the control. In a granted arm clamp eligible writer headroom by arm minus active host writers and the existing lower RAM/disk/CPU/quota/due/admission limit. Unknown or stale live occupancy suspends the arm. `d2a3ff320` on attended alpha implements the measured headroom seam: cherry-pick if still missing, scoped to the production feeder; preserve existing private host mappings. M2-ws §4's running intervals and lease counts are evidence about the comparison, not policy.

## State and ownership

- Read the active grant from the private attended-owner receipt supplied to `plangraph feed --once --live-facts --trial-grant FILE` and an attended schedule covering control and trial blocks. Read the schedule from protected site state under the tick lock independently of the caller's `--policy` and facts options. The signed schema-1 grant binds experiment V2, grant ID, host alias, policy and baseline digests, permitted arm, block start/end UTC ms, decision reference and absolute p90 ms. Replay uses `plangraph feed --once --dry-run --trial-bundle DIR`, embedding the schedule, grant and pinned outcome sources for historical validation. These inputs are mutually exclusive. Replay claims and launches zero work and writes no latch or decision log.
- Under the existing tick lock (`feeder/runtime.rs:285–298,342–349`), durably record active grant/arm and stop status with atomic file replacement and fsync of the file and parent directory before claims or sends. The private site policy identifies whether a trial is scheduled, allowing a missing latch to be distinguished from an unscheduled tick. An unreadable, missing-in-active-window or unreconciled state refuses all sends until a verified stop or rollback is persisted. Re-read outcomes and evaluate the stop before dispatch and before each send. A stopped grant never reactivates. A committed stop selects control on retry even if the later `events.jsonl` append at line 385 failed. A cleanly expired grant selects control. Already-started writers retain ownership. Crash recovery reconciles pending reservations and admission identities before granting capacity. Store audit and stop reasons in the existing stream as evidence.

## Call paths

- Every acting tick passes the trial guard before `workflow.rs::tick`. `runtime.rs:33,201–213` defaults to saved facts and applies measured capacity only on the live path. During an active V2 block, refuse both default saved facts and explicit `--facts` before claims, including control blocks in the switchback. Live ticks clamp the existing measured budget. Outside enrolled windows ordinary policy applies.
- Recheck grant, stop and effective occupancy in `feeder/adapters.rs::launch` immediately before the final spawner send at line 406, after `workflow.rs:272–301` has claimed work and allocated status. Return a definite not-started refusal on expiry or stop so the adapter removes its status reservation and workflow releases claims. Retain the current uncertain-send recovery and never release work that may have started. The existing E06 launch service stays behind the feeder adapter. The cap adds no review vote path.

## Reuse

- Extend `feeder/mod.rs::writer_limit`, `capacity.rs::apply`, and the feeder's emitted capacity reason. Own shared V2/V3 schema-1 outcome types and joins in `rust/worker-core/src/trial_outcomes.rs`. The acting admission owner seals experiment, grant, block, arm, policy digest, dispatch ID, run/generation, execution host, accepted-admission UTC ms and all admitted item keys. V2 and V3 use separate grant and stop records. Each producer owns admission for its own experiment.
- The worker monitor produces a schema-1 terminal OOM receipt from its own run-scoped Linux cgroup v2 `memory.events.local` oom_kill increment, sampled before workload entry into its exclusive run scope and at exit before teardown. The run-group launch owner at `run/group_unix.rs:154–200` must fence initial entry until it captures a baseline for the fresh scope. An unfenced or unsupported run reports unknown. Its row binds host, run, generation, scope identity, interval, increment or null and attribution reason. Host-wide `oom_kill_delta` (`run/record.rs:240–249`, `fleet_series.rs:201`) is corroboration only. Join through the immutable admission row and U1 execution identity. Confirmed attributable OOM stops that arm. An unsupported scope, missing/mismatched terminal receipt, or host-wide increase without complete attribution for overlapping writers suspends treatment and latches an unknown-evidence stop pending attended disposition. Use V1's lease terminal status for timeout headroom evidence.
- The attended collector reuses `ci_select/dispatch.rs:180,256` for exact run-attempt lookup. It exports versioned CI job rows from the configured repository's protected required-check inventory and Actions API: repository, candidate head, workflow/job identity, run ID, run attempt, check start and terminal UTC ms, and conclusion. Start the latency clock at owned admission. End at completion of the first required gate attempt for each admitted item/head, chosen in CI start order for the pinned required check identity. Report a failed first attempt and any unfinished or missing attempt separately, preserving the original latency across reruns. Join each item to candidate heads using the native acceptance ledger's exact head and item list, bound to the admission/run witness, and the writer's bound candidate publication record, and join accepted heads using `review_acceptance.rs:25` plus exact-head successful CI. One batch head may witness each distinct item, and retries of the same (item, head) keep the original admission/arm. Conflicting ownership, orphan runs and incomplete observations are reported. Unknown required gate evidence prevents adoption and suspends the arm when the approved latency ceiling can no longer be evaluated. Deduplicate green (item, head) across CI reruns and publish covered and censored counts with p90. The manifest pins source queries and digests.

## Tests

- `live_trial_caps_apply_after_measured_headroom` drives production feeder decisions at 3/5/8 and baseline with lower physical limits and active work. `acting_trial_requires_live_facts_for_every_block` drives default, explicit `--facts` and `--live-facts` through the real tick. `feed_trial_stops_on_oom_timeout_or_expiry_across_restart` forces post-decision append failure and restart, unreadable state and a crash before send. `feed_trial_expiry_after_claim_releases_unstarted_reservations` drives the adapter, advancing a fixture clock during status allocation and distinguishing an uncertain start. `feed_trial_replay_requires_matching_grant_and_window` runs the exact documented command with bad and good receipts and no claims or writes. `trial_outcomes_join_overlapping_writers_batched_heads_and_reruns` drives the same replay and checks exclusive OOM, unknown attribution, multi-item heads, missing jobs and reruns. `run_scope_oom_witness_excludes_other_writer` drives the supervisor's scope fixture. Each test asserts behavior absent on the base.

## Acceptance

- Use two weeks of blocked switchback across four arms, matching weekday/UTC shift, queue class, reviewer load and deployed revision. Randomize blocks before observing outcomes and preassign each completed item to the arm at admission. Count deduplicated green item heads/day and p90 first-required-gate duration with failures/censoring reported. Require at least 10 eligible terminal writers and five occupied blocks per arm and at least 10% more green items/day over control. Compare per-writer lease timeout rate against control from same scope, and stop on one attributable OOM, any rise in lease timeout rate, or breach of the authorized p90 ceiling. Among passing arms take most green items/day, ties to lower cap. Drop failing arms, retain current cap on inconclusive data. Run card checks and publish before/after, workload, costs, and stop decisions from the private replay.

## Non-goals

- V3's host ranking and worker/resource safety floors are owned by their current policies.

### Command and scope handoff

The card and tree name the allowed writer paths, including regression tests carried from listed candidates. The candidate's legacy capability-registry hunk stays with S1/DUP-GATES. If the accepted S1/DUP-GATES registry has not landed, hand its owner the documented command and its entry point for the single future registry. Once deployed, use the S1 schema for registration.

Ship with: LE-PLACEMENT-DONE-BUT-WRITERS-HAND-PLACED
