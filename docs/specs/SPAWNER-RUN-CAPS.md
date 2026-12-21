# SPAWNER-RUN-CAPS

- plan_source. sb1 item contract from the attended batch order, D-5174, planning follow-up audit section 17 and D-7207. SHA-256 17ff4f895655ffeea721508568feb1988d7404a6623b73dffff769d79c4296fb
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 24d88b157330bc869f6ba8529d0666413fd499b0edf9bd785e1f0bf95770d17c
- tree SHA-256. d59d9c713eeb7c2a40a179452c820757e30c8b29b7c5dae962e870fa3c3e08b2
- evidence_after_deploy. Compare 14 days of writer and review outcomes, timeout hours, verdict-less reviews and false positives against the cited baseline; track class and stop reason.

## Objective

Enforce role run caps and stop proven tool loops and idle process trees in the Rust launch monitor.

## Decision sources

The source digest covers this UTF-8 contract locator, without a trailing newline.

> SPAWNER-RUN-CAPS — Enforce role run caps and stop proven tool loops and idle process trees in the Rust launch monitor. D-5174, planning follow-up audit section 17 and D-7207

- D1. D-5174's item contract sets Rust defaults of 25 minutes implement stall, 45 minutes implement hard cap and 10 minutes review hard cap, superseding the legacy 25/90/25 rules in `src/plangraph/spawner/run_watchdog_limits.py:73–80` on the Rust-owned path. Apply trusted class widening with the existing p90 table schema. Refuse a widened hard cap at or above the 100-minute Temporal wall and an implement stall window above its hard cap. Review first-output timing is independent of the implement stall window. The existing review-leg catalog and 600-second inline-review bound can only tighten the run cap. Compute one deadline from admitted start, including preparation and retry, and keep the earliest applicable bound. `run/review_silence.rs::ReviewInput` retains first-output timeout separately.
- D2. D-5174's item contract specifies three consecutive identical calls by normalized name and argument digest and a stop within five seconds. It supersedes the legacy six completed call/result pairs in `src/plangraph/spawner/stall_probe.py:108–176` for this Rust path. Ignore replayed event identities. Different calls or missing identity, tool name or args break the sequence rather than synthesizing a digest. AGY signal-only frames and partially observed Claude/OpenCode events cannot form a loop. Use the Codex item-event shape described at `src/plangraph/spawner/stall_probe.py:217–223`.
- D3. The 180-second rule replaces the derived legacy stuck window for Rust-owned runs. Start the clock on owned process start or last stdout byte. Stop only with a full interval of verified zero CPU from the same owned tree. A changed source, unknown membership, new or unreadable PID, parse failure, or incomplete sample resets the zero-proof interval. Keep positive CPU activity alive up to the hard cap. Compare native cumulative accounting units before any rounding. Preserve ordinary telemetry sampling and add an explicit completeness path for the detector in `run/resource.rs` and `cpu_linux.rs`.

- D4. Successful group cleanup publishes hard-cap expiry as `Status::Timeout` with `reason: run_hard_timeout` and exit 124. Implement stall, tool loop and stuck publish `Status::Stalled` with their typed reasons and nonzero exit. Preserve cancellation and `kill_incomplete` precedence. Suppress replacement when the run-wide cap expired. Reuse the existing review-timeout status path and receipt for an earlier review-leg deadline.

## State and ownership

Resolve caps at admission from the trusted class and configured table, carry a single absolute deadline across attempts, and persist effective role, limits and terminal reason. Apply the detector to owned runs after start. Use normal owned-group cleanup and terminal publication on stop; cancellation or process exit that wins publication keeps its outcome.

Register the Rust caps and watchdog outcomes in `capabilities.toml` against the updated run limits section of `docs/spawner-reliability.md`.

## Call paths

- E1. `rust/pg-spawnd/src/runs.rs::Runs::start_prepared` writes the validated limits and trusted harness identity into the existing RunSpec base/run record fields. `RunSpec` keeps its existing fields and callers.
- E2. `rust/worker-core/src/run/monitor.rs::monitor` owns one monotonic hard deadline across replacement specs. Read limits from the initial record. Preserve detector ownership across replacements, and clear attempt-local tool and CPU evidence when the process identity changes. `run/review_silence.rs` supplies tighten-only wall policy, and `run/finalize.rs` maps the monitor's typed reason to the terminal outcome.

## Reuse

- R1. Feed a bounded tool-event observer from the existing stdout capture in `rust/worker-core/src/run/capture.rs::feed` before text redaction. Reuse existing JSON framing where applicable. Add a Codex decoder and use a typed call observation channel with identity/name/args; leave the coarse `EventParser::feed` and `activity.rs::Signal` contracts unchanged. Persist only the stop reason, never arguments. Keep one pipe reader and use existing owned-group cleanup.

## Documentation

Mapped documentation updates cover the affected behavior in `docs/SPAWNER.md`, `docs/routing.md`.

Create the listed one-rule fragments using the exact source path as the pattern. Map `rust/pg-spawnd/src/run_caps.rs` to `docs/spawner-reliability.md`. Map `rust/pg-spawnd/src/run_caps_tests.rs` to `docs/spawner-reliability.md`. Map `rust/worker-core/src/events/codex.rs` to `docs/spawner-reliability.md`. Map `rust/worker-core/src/run/run_caps_tests.rs` to `docs/spawner-reliability.md`.

Before dispatch, replace each docs-map placeholder in the card and tree with the canonical fragment path derived from the mapped source pattern by SHA-256. Recompute both spec digests after expansion. The placeholder identifies one fragment.

## Tests

- X1. E1, changed. cargo target pg-spawnd::run_caps::tests::run_caps_role_defaults_and_class_overrides. Asserts B1's effective admission bounds. Register the planned sibling test file under the policy module. Test files: `rust/pg-spawnd/src/run_caps_tests.rs` (new).
- X2. E2, changed. cargo target pg_worker_core::run::monitor::run_caps_tests::run_caps_identical_calls_stop_owned_group. Asserts B2's loop checks. Test files: `rust/worker-core/src/run/run_caps_tests.rs` (new).
- X3. E2, changed. cargo target pg_worker_core::run::monitor::run_caps_tests::run_caps_silent_owned_tree_cpu_evidence. Asserts B3's stuck and hard-cap checks. Test files: `rust/worker-core/src/run/run_caps_tests.rs` (new).

- X4. E2, changed. cargo target pg_worker_core::run::monitor::run_caps_tests::run_caps_preserves_deadline_and_terminal_status. Asserts B3's replacement deadline and terminal status. Test files: `rust/worker-core/src/run/run_caps_tests.rs` (new).

- X5. E2, changed. cargo target pg_worker_core::cpu_linux::tests::run_caps_proc_evidence_requires_complete_samples. Asserts B3's unknown-evidence behavior with unreadable stats and a changed process identity. Test files: `rust/worker-core/src/cpu_linux_tests.rs` (changed).

## Non-goals

- N1. RL14 activation remains separate. Existing Python stays frozen; migrate any remaining supported Python-owned run to Rust before changing its behavior.

## Open questions

- Do polling and changing-result exceptions also apply? Options are the exact three-call item rule or a separately approved exception. Default is the explicit item rule for complete calls, with measured false positives reported.
- The 14-day sentence is truncated. Options are a post-deploy measurement report or a threshold-based close gate using restored keeper text. Default is measurement and report pending confirmation.

## Acceptance

Run the card's `check_cmd`. Each focused Cargo filter must execute its named tests.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Fake clock verifies revised defaults, successful widening, rejection at or above Temporal's wall, and malformed table handling. The effective deadline keeps any tighter catalog or inline cap. | X1 |
| B2 | E2 | Three complete equivalent calls stop within five seconds. Replay, interleaved different calls, missing args and AGY signal-only events do not create a loop. | X2 |
| B3 | E2 | Silence plus complete zero CPU stops at 180 seconds. Positive CPU, missing proc evidence, changed membership or counter reset cannot prove stuck. The original retry deadline still terminates the run with Timeout. The separate 25-minute implement stall emits Stalled. | X3 X4 X5 |
