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

### Gateway serving evidence

`gateway_witness.rs::prepare` attaches a run-and-attempt session tag to the
active OpenCode provider whose endpoint matches the operator's OmniRoute
endpoint. At successful completion, the Rust supervisor checks the gateway's
2xx rows for that tag and persists the unique matching model and
`response-side-gateway-call-log` witness in the run and serving attempt.
Missing, ambiguous, or mismatching rows leave the seat unwitnessed. The
consumer and the S1/S15 requirements stay in force. Client-direct Go and
Zen launches have no OmniRoute response witness.

### Open owner decision for Sonnet

The Rust split join has a narrow existing `cli_reported` Sonnet exception.
The stored train-delta vote requires a gateway call-log witness on the run
and its serving attempt. Under that rule SubQ and native CLI Sonnet do not
form a stored pair. The owner can choose a gateway-routed Sonnet leg or
define a stored CLI witness class with proof of the closed stream's model
report, exact head, and serving attempt. This round records the options.

### Split review invariants

Coverage is one positive vote per independently witnessed family on a scope. Two
families must cover every scope. Negative votes block approval even after two
passes. A guard rejection also blocks approval and carries no family credit.
The join prefers REQUEST_CHANGES over FAIL. With neither, an outstanding seat
or an uncovered scope with some usable evidence yields PENDING. A final group
with no votes, guard rejections, or outstanding seats yields NOREVIEW.

Vote and coverage ownership below refer to the terminal exact-head join.
An answer can affect the join only after the run exits successfully.
Spare eligibility also requires fallthrough to be enabled and an admitted leg
to remain. After a refusal, retain any scopes the spare actually started.

| Seat or launch state | Vote | Covers scope | Spare | Join result | Deciding functions |
| --- | --- | --- | --- | --- | --- |
| S1. PASS or ACCEPT with valid evidence | Positive | One family | If fewer than two families cover the scope | PASS with full coverage and all seats settled, otherwise PENDING | `review_text.rs::classify_answer`, `review_part_acceptance.rs::evaluate_review_join`, `review_part_families.rs::fill_uncovered` |
| S2. REQUEST_CHANGES from the answer | Negative | No | Stop | REQUEST_CHANGES | `review_text.rs::classify_answer`, `review_part_acceptance.rs::join_votes` |
| S3. FAIL from the answer | Negative | No | Stop | FAIL | `review_text.rs::classify_answer`, `review_part_acceptance.rs::join_votes` |
| S4. Apparent PASS rejected by a recorded FAIL or HALT guard | None | No | Stop | FAIL, including when the guard rejected an absent serving witness | `review_text.rs::classify_answer`, `review_part_acceptance.rs::evaluate_review_join` |
| S5. HALT from the answer | Negative | No | Stop | FAIL | `review_text.rs::classify_answer`, `review_part_acceptance.rs::join_votes` |
| S6. FAIL or HALT recovered from the archived answer | Negative for an explicit answer, none for a guard rejection | No | Stop | FAIL in the live join and saved history | `review_health.rs::answer`, `review_text.rs::classify_answer`, `review_part_acceptance.rs::evaluate_review_join` |
| S7. Completed with no parseable verdict | None | No | Yes if uncovered | PASS if other settled seats cover every scope, PENDING if the join is incomplete, NOREVIEW if all seats lack evidence | `review_text.rs::classify_answer`, `review_part_families.rs::joined_verdict` |
| S8. Missing scope, tools unavailable, or diff unreadable, with any answer or guard verdict | None | No | Yes if uncovered | Same as S7 | `review_text.rs::classify_answer`, `review_part_attempt.rs::next_leg`, `review_part_families.rs::joined_verdict` |
| S9. Recorded NOREVIEW or no_verdict, including a suppressed apparent PASS | None | No | Yes if uncovered | Same as S7 | `review_text.rs::classify_answer`, `review_part_families.rs::joined_verdict` |
| S10. Queued or running | None until terminal | No | Yes if uncovered after waiting | PENDING unless blocked by a negative verdict or guard rejection | `review_text.rs::completed_seat_verdict`, `review_part_acceptance.rs::evaluate_review_join` |
| S11. Compatible reused PASS from an earlier manifest | Positive | One family on the destination scope | If fewer than two families cover the destination | Same as S1 | `review_part_acceptance.rs::reusable_part_receipts`, `review_part_acceptance.rs::evaluate_review_join` |
| S12. Spare launch refused for capacity or availability | None for the refused launch | No | Continue to the next admitted leg on uncovered scopes | Join retained evidence and report the refusal | `seat_fallback.rs::is_unavailable`, `review_part_families.rs::fill_uncovered` |
| S13. Spare launch fails with another error, including concurrent dispatch | None for the failed launch | No | Stop | Return the error. Save the failure on any reserved attempt before returning | `seat_fallback.rs::is_unavailable`, `review_part_executor.rs::run` |
| S14. Failed or interrupted run, dry-run preview, or missing run record | None | No | Yes if uncovered on live dispatch | Same as S7 for a terminal failure. A preview has no join verdict | `review_text.rs::completed_seat_verdict`, `review_part_attempt.rs::inspect` |
| S15. Claimed vote with invalid serving witness, scope binding, PASS evidence, or reuse provenance | None | No | Stop with validation error | Error | `review_part_acceptance.rs::evaluate_review_join`, `review_part_acceptance.rs::join_votes` |

The answer reader applies scope unavailability and recorded no-verdict before
interpreting the answer. A guard rejection requires an apparent positive answer.
Missing output and synthetic diagnostic footers supply no vote. The dispatcher
and join use the same rendered answer, including when it came from an archived
log and begins with a brace. Compact history keeps the distinction between an
answer FAIL and a guard rejection so revalidation preserves the result.
A published text-only artifact can recover dissent. Approval requires the
original rendered answer and serving witness.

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
