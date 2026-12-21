# SPAWNER-RUN-CAPS

- plan_source. sb1 item contract from the attended batch order, D-5174, planning follow-up audit section 17 and D-7207. SHA-256 17ff4f895655ffeea721508568feb1988d7404a6623b73dffff769d79c4296fb
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 01ba61a560676f99fc059b5a6b83781d874edee11261d8dc3ef88366120fb856
- tree SHA-256. 17c978e56c2e82e584a26763817ae7980e8754455373d4711a5cbcc7a6824946
- evidence_after_deploy. Compare 14 days of writer and review outcomes, timeout hours, verdict-less reviews and false positives against the cited baseline; track class and stop reason.

## Objective

Enforce role run caps and stop proven tool loops and idle process trees in the Rust launch monitor.

## Decision sources

The source digest covers this UTF-8 contract locator, without a trailing newline.

> SPAWNER-RUN-CAPS — Enforce role run caps and stop proven tool loops and idle process trees in the Rust launch monitor. D-5174, planning follow-up audit section 17 and D-7207

- D1. Use 25 minutes of implement stall, a 45-minute implement hard cap and a 10-minute review hard cap. Apply role and card-class p90 widening through the registered table. `src/plangraph/spawner/run_watchdog_limits.py::class_limits` supplies the table shape and rejects malformed values. The 100-minute Temporal window remains the outer budget.
- D2. Three identical consecutive tool calls, keyed by tool name and normalized argument digest, trigger `tool_loop` within five seconds of the third. Ignore duplicate events for the same call identity. Reset on a different call and preserve the approved polling carve-out if confirmed. `src/plangraph/spawner/stall_probe.py::ToolLoop` is the behavior reference.
- D3. Three minutes without stdout plus verified zero process-tree CPU delta yields `stuck`. Positive process-tree CPU keeps the build alive up to hard cap. Unknown or incomplete CPU sampling supplies no zero proof. Use owned process identities and age from the monotonic clock (`rust/worker-core/src/run/monitor.rs::monitor`, `rust/worker-core/src/run/resource.rs::probe`).

## State and ownership

Resolve caps at admission from the trusted class and configured table, carry a single absolute deadline across attempts, and persist effective role, limits and terminal reason. Apply the detector to owned runs after start. Use normal owned-group cleanup and terminal publication on stop; cancellation or process exit that wins publication keeps its outcome.

## Call paths

- E1. `rust/pg-spawnd/src/runs.rs::Runs::start_prepared` supplies role and class limits for placed implement and review runs.
- E2. `rust/worker-core/src/run/monitor.rs::monitor` enforces the monotonic run budget and watches the owned harness and its children. Retry keeps the original hard deadline.

## Reuse

- R1. Use `rust/worker-core/src/events/mod.rs::EventParser` and the existing bounded reader, CPU sampler and owned-group cleanup. Keep per-attempt RL14 watchdog definitions and independent signals distinct in the record. Use the historical off-main run-caps tests as fixtures only. The implementation and new assertions belong in Rust.

## Tests

- X1. E1, changed. cargo target pg-spawnd::runs::run_caps_tests::run_caps_role_defaults_and_class_overrides. Asserts B1's effective admission bounds.
- X2. E2, changed. cargo target pg_worker_core::run::monitor::run_caps_tests::run_caps_identical_calls_stop_owned_group. Asserts B2's loop checks.
- X3. E2, changed. cargo target pg_worker_core::run::monitor::run_caps_tests::run_caps_silent_owned_tree_cpu_evidence. Asserts B3's stuck and hard-cap checks.

## Non-goals

- N1. RL14 activation remains separate. Existing Python stays frozen; migrate any remaining supported Python-owned run to Rust before changing its behavior.

## Open questions

- Do the approved polling and error-result exceptions in legacy `ToolLoop` apply to the three-call rule? Options are apply the exact three-call rule from this contract or carry the exceptions after policy confirmation. Default is the contract's three-call rule.
- The 14-day sentence is truncated. Options are a post-deploy measurement report or a threshold-based close gate using restored keeper text. Default is measurement and report pending confirmation.

## Acceptance

Run the card's `check_cmd`. Each focused Cargo filter must execute its named tests.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Fake clock verifies role caps, positive class widening, malformed-table refusal and a cap inside the Temporal budget. | X1 |
| B2 | E2 | Three equivalent tool uses stop the run within five seconds; two calls, duplicate event IDs and an intervening different call leave it running. | X2 |
| B3 | E2 | Silence plus known zero CPU stops at 180 seconds; positive and unknown CPU keep the run alive until its hard deadline. | X3 |
