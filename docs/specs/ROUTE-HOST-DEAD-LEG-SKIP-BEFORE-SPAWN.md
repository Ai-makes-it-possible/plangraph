# ROUTE-HOST-DEAD-LEG-SKIP-BEFORE-SPAWN

plan_source: Supplied item contract for plangraph:ROUTE-HOST-DEAD-LEG-SKIP-BEFORE-SPAWN, batch sb11-1102
base commit: 38e38aaee
card SHA-256: 8d75e112e9e4c2db74a601c3fbed4e156a444ec14f47b4de398d7d29abb70b3a
tree SHA-256: 3d1d105853a69b8a1ebbd98bf158f97faef0c6128f58c4aad12a28a071d1de76
evidence_after_deploy: Attach the preregistration, eligibility query and two UTC baseline weeks before activation. Compare the same denominator over two trial weeks. Record harm and benefit and the keep/drop outcome including censored eligible work.

## Objective

Coalesce availability refusals for the same eligible head, part and route until availability changes.

## Decision sources

Plan A9 and D-7176 require a prospective comparison with an eligible-part denominator. Earlier same-item changes landed pin fallback and pre-reap limit booking. Keep those current semantics. Coalesce only the availability refusal class in the gate's structured result. Identity is repository, eligible head, part, route identity and a stable availability revision. Inputs that change membership or ability to launch change the revision. Polling timestamps and cosmetic diagnostics do not. A healthy transition invalidates a refusal immediately.

Q1. Which benefit and harm limits should be preregistered? Choose between approve a positive minimum refusal-rate reduction and a finite p95 lead-time budget, or require improvement with zero tolerance for attributable delay and starvation. The proposed default is to require fewer refusals per eligible part, zero newly delayed eligible work and zero starvation events. Get approval before collecting the baseline.
Q2. Which durable event represents eligibility at the planner boundary? Choose between an existing eligible-part event with exact-head identity, or a new observation written at eligibility resolution before availability is evaluated. The proposed default is to use the existing event only if its coverage is demonstrated.

## State and ownership

The route owner maintains one scoped observation per key and semantic availability revision, with atomic compare-and-publish for concurrent requests. Restart rebuilds from durable observations. Older/unknown revisions fail open to a fresh evaluation. Suppress duplicate diagnostic publication only. Evaluation and retry cadence remain live. Count every eligible part, including eventually launched parts with zero refusals, once per window. Refusal retries remain distinct events for baseline measurement. Preregister UTC windows and retain the query and raw outputs.

## Call paths

E1. Sequence executor changes after the required-group hold when that cut is active. The CLI relays exact head/part identity through `rust/pg-spawnd/src/review_part_cli.rs::run`. Capture the real admission result in `rust/pg-spawnd/src/review_part_executor.rs::run` at `rust/pg-spawnd/src/review_split.rs::admit_group` and the named pre-spawn availability result handled by `rust/pg-spawnd/src/seat_fallback.rs::is_unavailable`. Use a typed availability cause shared with fallback. Only pre-spawn availability evidence reaches the coalescer. Use the current candidate membership and bookable availability state as its revision. Keep real provider bookings and post-launch outcomes on their existing paths.
E2. Extend the Rust route-shadow reporting path with the eligibility denominator, time-to-first-admitted-run including censored pending units, and number and longest age of starved eligible parts. Collect two baseline weeks before enabling dedup, then two comparable trial weeks. Record window changes in workload mix, host mix, policy and provider availability. Drop the trial if suppression delays any eligible work or crosses the approved limit.

## Reuse

Keep route state and existing refusal booking separate from coalescing the report. Use existing route-shadow input and presentation conventions. Legacy pin booking remains in place. If a legacy scheduler is in scope, measure its exact eligibility read and sequence it through the same Rust boundary under R11.

## Tests

- **E1**, new test in a changed file, `rust/pg-spawnd/src/review_part_executor_tests.rs`, `availability_refusal_deduplicates_until_semantic_state_change` drives the real review-part executor using controlled availability input and the established binary test fixtures. Assert a single refusal for an unchanged eligible head, part and route, and immediate renewed admission or refusal when that state changes.
- **E2**, new test in a changed file, `rust/plangraph-cli/tests/route_shadow.rs`, `refusal_trial_counts_all_eligible_parts_and_reports_guardrails` drives offline prospective baseline and trial replay.

## Non-goals

Ordinary test failure, pin fallback and real provider rate-limit booking retain their existing semantics. Avoid a negative cache that blocks an otherwise eligible dispatch.

Document this cut in `docs/spawner/AVAILABILITY-REFUSAL.md`. The spawner area fragment covers the mapped reference within its line cap.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd availability_refusal_deduplicates_until_semantic_state_change && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test route_shadow` and the card smoke checks. Verify every listed E-row runs at its named target. Attach green CI and the item's required independent review.
