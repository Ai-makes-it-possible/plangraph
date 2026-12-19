# SSA-CUT-TIME-BUDGET

- plan_source — Supplied keeper digest for `plangraph:SSA-CUT-TIME-BUDGET`. Router decisions checked in the data ledger at `fd59ea8b`.
- base commit — `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256 — `57c2afc50b8cc6e671573967ac54561ea2a6c9c4de4b1beb15d441ff9f22cbe7`.
- tree SHA-256 — `fa1744b775f992834ebbbffab15409a5b01e2e26d7c18625806831d54a783264`.
- evidence_after_deploy — Attach the versioned six-class shadow report, source coverage, observed takeovers, validated settings and any pending push ruling.

## Objective

Set urgent-class polling and takeover parameters from measured shadow latencies and report the observed takeover rate of each class.

## Decision sources

- Rule 3.48 and D-6578 define a 90-second pull-source receipt ceiling and the initial 60-second scan. The rule permits shorter polling after shadow measurement and calls for a separate decision before building push delivery. D-7166 adds the supervised boundary: by 70 seconds a missing receipt triggers fallback through the current wake path with no operator alarm, and at 90 seconds a missing receipt requires the operator alarm. See `router/DECISIONS.md:112`, `router/docs/decisions-log.md:74`, `:659`, and `docs/session-cutover-model.md:27`.
- Measure GO rows, grant answers, main red, failed or unknown runs, lease margin, and BLOCKED or FAIL addressed to the role. Use the corresponding six `UrgentClass` variants in `rust/pg-session-cutover-model/src/params.rs::UrgentClass`. The evidence input is the SSA-A2-SHADOW-DIGEST export for a named role set and immutable observation window, with stable event identity and source, occurrence, detection, first takeover, wake and first valid receipt times. Lease margin starts at the configured margin crossing. Use the first eligible observation for an event and the receipt of the correct role and owner. Distinguish a lost observation, a still-open observation and a completed late receipt. The repository's synthetic B21 trace verifies invariants and supplies no measured timings (`docs/session-cutover-model.md:68`, `docs/state-shadow.md:44`). Obtain the real A2 evidence and record its provenance before freezing values. The attached digest supplies no samples.

## State and ownership

Keep the evidence with the owning shadow role and publish a sanitized aggregate and the selected class values with their source window in `docs/session-cutover-model.md`. For each class report occurrence count, eligible takeover count, unique events that triggered takeover, the ratio to eligible events, first receipts over 90 seconds, missing observations, and sample count plus median, p95 and maximum for detection and receipt delay. An event is eligible for the rate denominator if a valid early receipt is observed or the window follows it through the takeover deadline. Report censored events separately, count takeover once per event, and give a zero denominator an unavailable ratio. Report timing tails and missing coverage separately for each source sharing a class. Use sanitized fixtures in Rust tests. Preserve generation fences and the inclusive receipt rule (`docs/session-cutover-model.md:17`, `:34`).

## Call paths

- Add `plangraph state calibrate --role ROLE --observations FILE` to `rust/plangraph-cli/src/state_shadow/mod.rs::run`. Read the immutable export and print the aggregate and candidate settings as JSON without changing role state. Exit nonzero for missing class coverage or invalid event identity/order, with a structured reason. The shadow configuration may consume a validated profile only after its evidence and proposed settings have been reviewed.
- Replay the measured timestamps against tick-aligned candidates. Choose the longest polling cadence that passes the worst observed source-to-receipt delay with a full polling interval and the measured post-discovery maximum. Use the current 60-second ceiling for the polling search. Choose the latest phase-aligned takeover threshold consistent with measured wake-to-receipt headroom and a complete supervisor period, using one shared period if that satisfies every class. Require `takeover + supervisor <= 70`, `takeover + supervisor <= bound` and `bound <= 90`. Validate the chosen profile with `Params::check_supervised`; keep the unsupervised model's earlier alarm ordering valid as checked by `Params::check`. For example, 70 seconds is a maximum takeover execution age, so the threshold must leave a supervisor pass before it. Keep the existing timer scan owner and use the shortest chosen cadence among sources sharing its loop (`rust/pg-session-cutover-model/src/params.rs::Params`, `rust/plangraph-cli/src/state_shadow/mod.rs::scan`, `docs/state-shadow.md:3`).
- Record a source as requiring a durable push decision if the fastest feasible poll still misses either measured bound. A proposed push must survive restart, deduplicate by event identity, and acknowledge only a durable receipt. Hold parameter promotion for an unresolved or unmeasured urgent class and bring the evidence to routing for that decision under rule 3.48. This slice can exercise the profile in shadow. Production wake or routing changes require separate GO.

## Reuse

Extend the existing `Params` validator and supervisor replay, and use the shadow journal's stable cursor and event identity to join observations (`rust/plangraph-cli/src/state_shadow/journal.rs`, `rust/pg-session-cutover-model/supervisor/src/trace.rs`). Keep ordinary digest timing separate from urgent polling and supervisor timing.

## Tests

- `measured_profile_covers_all_urgent_classes` drives the model parameter entry point with six distinct class rows and tests a max-boundary profile, a profile one tick late, a missing class, and an unmeasured source. The base has uniform defaults with no measured class scan profile.
- `shadow_report_counts_unique_takeovers_and_censored_events` drives the measured replay/report with repeated wake retries, events on both sides of the observation cutoff, an exact 90-second receipt, a stale-generation receipt, and missing detection. Assert the per-class totals, eligible denominator and refusal to freeze an uncovered source. Preserve the existing supervisor trace for no alarm at takeover and alarm at the receipt ceiling (`rust/pg-session-cutover-model/supervisor/tests/fixtures/timing-v1.json`).

## Non-goals

Keep active mode, digest cadence and push infrastructure outside this slice. Keep the B21 synthetic fixture as an invariant check.

## Acceptance

The model and supervisor test suites pass. The submitted report names all six classes and attaches reproducible aggregate evidence, chosen settings and validation for each source, or a named evidence or push-decision blocker for that source. Claim calibration complete only when each class has sufficient coverage and a validated profile.
