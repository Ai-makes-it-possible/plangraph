# MUSE-EMBER-REQUIRED-REVIEW-SEAT-OPENCODE-GO-FIRST

plan_source: pipeline-plan-1095 (D-7340) and attended-impl-1096 (round 2)
base commit: 1d565231e3fac7a495063e288ea4d698a4f6bcb5
card SHA-256: 225f24f98dcb8a99935f55bbd63eff045dce288d1ef21821d44e8e584ef8d448
tree SHA-256: 5a10807031661b3fed8b09234e010ec9211232f394693fffb4b03bc058bd7311
evidence_after_deploy: Read back the admitted chain with the first family unavailable.

## Objective

Start two independent review families per scope using the first two available legs in route order.

## Decision sources

D1. `rust/worker-core/src/review_part_acceptance.rs::REQUIRED_LEGS` is the ordered Rust source for review seats. The checkout has no Rust route loader for `catalog/ai-registry.json`. The order is OpenCode Go Muse Ember 1.1 at max, OpenCode Go SubQ Savant at max, OpenCode Go DeepSeek V4.1 Flash, then native Claude Sonnet 5.5 at high. The table excludes Kimi, GLM, Meta-key and Gemini-key legs.

## State and ownership

D2. Dispatch consumes admitted legs and keeps the existing role, writer and capacity fences. Start attempts in chain order when a launch refuses for capacity or availability. Split dispatch keeps the initial two families independent and fills incomplete scopes from the remaining chain. Reuse the existing manifest, run IDs, provenance and locks.

## Call paths

- E1. `rust/pg-spawnd/src/seat_fallback.rs::seat_plans` projects the Rust table onto the adapter's admitted leg list. `rust/pg-spawnd/src/review_part_families.rs::dispatch` and `rust/pg-spawnd/src/seat_fallback.rs::start_seats` use that projection before reserving two families.
- E2. `rust/worker-core/src/review_part_acceptance.rs::validate_review_join_with_families` validates two distinct serving families per scope. The review GO and train gates use the same leg identities in `rust/plangraph-cli/src/router_batch.rs::go_row` and `rust/plangraph-cli/src/land/accept.rs::counting_rule`.

## Reuse

Use the existing planner’s admission, OpenCode provider effort defaults and Claude CLI model-report check. Sonnet is eligible when the planner admits it under its host, writer-family and quota policy. Keep the stamp, checked-head, file evidence, verdict and family provenance requirements.

## Tests

- X1. `unavailable_muse_starts_subq_then_deepseek` reproduces the reported missing-Muse refusal before dispatch.
- X2. `review_seat_chain_orders_legs_and_excludes_other_families` verifies ordered fallback through Sonnet with all excluded candidates present.
- X3. `rate_limited_muse_launch_advances_to_subq_and_deepseek` injects a launch-time rate limit. Worker-core and GO tests verify that later families count and reject wrong serving identities.

## Non-goals

Local Rust changes only. The Python planner and live gateway remain outside this change.

## Acceptance

Run the seat-fallback, worker-core review acceptance, routing and registry Rust tests. Run the registry renders in check mode, Clippy, formatting, commit and changelog gates, and scrub.
