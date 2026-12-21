# Measure the writer cascade on a fixed shadow cohort

plan_source: Supplied item `plangraph:WRITER-CASCADE-SHADOW`, sb4 order, 2026-12-21 10:33 UTC.
base commit: 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
card SHA-256: b42a7d8bb5e66f95b14037d1bbcdd583e688a938ec620897bf1a74d6ffe1170b
tree SHA-256: 0ce9efa77bce9d476514a3c0cc8534368f5f8837ea8d812c0167ffec75bfa532
evidence_after_deploy: After attempt-row coverage is confirmed, publish the pinned cohort report with samples, missing held-out checks and cost, time and round metrics.

## Objective

Compare the shadow cascade and production writer on up to 30 paired low-risk batches using attempt rows and independent verification.

## Decision sources

D-6678 authorizes shadow only. Include at most 30 low-risk batches, five to eight items each, once `LE-ATTEMPT-ROWS-MISSING-ON-MOST-SPAWN-PATHS` supplies attempt rows. D-6749 removes ROUTE-UTILITY-LIVE as a prerequisite. Use structured card risk, batch membership, exact base and identical criteria for both arms. Bind arm, serving writer/reviewer identity, attempt ID and candidate head to those inputs.

## State and ownership

Persist a cohort with a lifetime cap of 30 distinct batch identities. Claim each slot once, reconcile interrupted dispatch by the same arm identity and record missing results explicitly. Shadow worktrees and review access are isolated from production. Give the shadow path no production publish or merge authority, including from a tool inside the writer session. Clean up the owned worktree after evidence capture. Production assignment and settlement stay with their existing owners.

## Call paths

Add opt-in intake and report delegation to `rust/plangraph-cli/src/feeder/runtime.rs::run` and its decision path, beside the existing dry-run and shadow-record handling (lines 345–386). Keep `feeder/run.rs::Run` as the run-record view. Use the feeder to admit shadow work and the native launcher to enforce separate output. Use the same report for both arms. Record total cost and cost per verified candidate, with explicit denominators, time and tokens per round and escalation, and rounds to accepted verification after strong-review findings. Unknown or absent verification is “no held-out check.”

## Reuse

Use `rust/worker/src/attempt.rs::AttemptResult`, `rust/plangraph-cli/src/feeder/attempts.rs`, native workspace confinement and existing owner run records. Use the bounded sample pattern in `feeder/shadow.rs` without mixing experiment state into production telemetry.

## Tests

- `writer_cascade_shadow_never_publishes_to_production_refs` drives the default shadow launch with a fixture forge and checks the unchanged production branch refs and route table. Pair the feeder fixture with a native launcher test of the production-ref denial.
- `writer_cascade_shadow_caps_distinct_batches_across_restart` retries an ambiguous dispatch and rejects a 31st batch.
- `writer_cascade_shadow_reports_attempt_cost_and_missing_held_out_check` covers paired passes, failure, escalation and absent cost or verification, with per-class denominators.

## Non-goals

This experiment confers no production route change or writer promotion.

## Acceptance

Run the card check. Pin cohort criteria, serving writer and held-out protocol before the trial. Publish the per-class metrics with paired sample count, unknowns and both arms' attempt receipts.

## Open questions

- Which writer and verifier pair are authorized? The options are one named cheap writer and a shared independent strong verifier, or a predeclared cascade and the same common verifier. The proposed default is fixed cheap writer with shared strong verification pending routing and cost approval.
- Which held-out oracle and cost basis apply? The options are independently prepared checks or a blind strong review, and marginal or allocated subscription cost. The proposed default is independent checks where available, explicitly missing elsewhere, and report both cost bases only when supported by attempt data.
