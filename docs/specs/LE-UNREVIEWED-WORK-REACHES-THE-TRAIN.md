# LE-UNREVIEWED-WORK-REACHES-THE-TRAIN

Prove counted independent review coverage for main-bound PRs

- plan_source. Supplied plangraph item brief, sb14-1102, ordered 2026-12-21 at 12.33 UTC.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 24d179696163076681575b54f1ed391f45f375337c775403ea5c86a862bd1078
- tree SHA-256. 5996c8b73c685d1b47f69598533678388e40c0ed9d05f195e18cf50d8c1e3e26
- evidence_after_deploy. Attach a reviewed main-bound PR's per-part report and Keeper review-missing output, showing admitted families, missing-item refusals and queue eligibility.

## Objective

Seat an available independent reviewer promptly and refuse queue admission until every part has its protected review coverage.

## Decision sources

D-7208 and D-7221 supply the original review and coverage contract. Under D-7267 the train-cut target is superseded by the independent main PR and queue rules in `AGENTS.md`, with D-7266 for legacy tranches. Two reviewer families outside the writer families are required until T2 is enforced. After activation use one for normal parts and two distinct families for strict parts, with a delta vote for a strict fix tail. The base's fixed D-7221 seat identities in `rust/worker-core/src/review_part_acceptance.rs::REQUIRED_LEGS` are historical gate defaults. Any change to witness eligibility requires protected policy approval.

## State and ownership

E1. Keep capacity waits attached to an identified review part/head with its eligible families and bounded retry state. Start one eligible available family before blocking for any remaining coverage. Receipt acceptance retains exact candidate binding, counted family and claimed disposition. Cancellation or expiration releases capacity and records the missing reason. E2. At admission use fresh protected tiers and independent receipts, including integration scope, and report missing coverage per part. Reuse unchanged eligible receipts under the existing delta rules. E3. Coverage and Keeper review-missing share effective bindings and report an unavailable index explicitly rather than converting it into no gaps.

## Call paths

Drive the normal review part dispatcher and the main PR candidate review gate selected in the question below, keeping legacy tranche checks until retirement. Extend `rust/plangraph-cli/src/land/review_missing.rs` and its existing CLI fixture through the keeper facts boundary. Check index health and proof on the same repo/head/item identities. Retain the existing authenticated Keeper facts endpoint. If it lacks needed facts, stop to revise scope before implementation.

- E1. Independent seat admission.
- E2. Main PR candidate review coverage.
- E3. Keeper missing-coverage projection.

## Reuse

Use `rust/pg-spawnd/src/review_part_families.rs::dispatch`, `rust/worker-core/src/review_part_acceptance.rs::validate_review_join_with_families`, and the choke-point and tranche behavior in `docs/specs/PIPELINE-REVIEW-CHOKE-POINTS.md` and `docs/specs/COMBINED-RANGE-REVIEW-GATE-ON-ALPHA.md`. Carry forward the independent scope and reject inaccurate witness claims.

## Tests

- X1. E1, new. `rust/pg-spawnd/tests/review_quota.rs`, Cargo target `review_quota::one_eligible_family_starts_while_second_family_waits`. Covers B1. Use two fixture families, one unavailable. Assert immediate dispatch of the eligible family, no second-family false credit and supplement when capacity returns.
- X2. E2, new. `rust/plangraph-cli/src/review_gate_tests.rs`, Cargo target `plangraph_cli::review::gate::tests::main_queue_review_names_uncovered_strict_parts`. Covers B2. Drive PR candidate admission with one eligible family, strict and normal parts, stale and wrong-family receipts, and protected T2 off/on. Assert item reasons and pre/post activation counts.
- X3. E3, changed. `rust/plangraph-cli/tests/review_missing_cmd.rs`, Cargo target `review_missing_cmd::review_missing_ranks_paths_and_matches_counted_seats_by_repository_head_and_item`. Covers B3. Check real projections for missing coverage and index unavailable/recovery, exact repository/head/item and no stale evidence.

## Non-goals

The old train and new alpha/beta intake stay retired. Incidents already owned by the review choke-point fixes retain those owners.

## Acceptance

Pass the card commands and demonstrate one main-bound PR whose report binds each part including strict fixes and integration to counted eligible families. Keeper review-missing must return data for that repository under the normal index path.

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | An eligible family is seated promptly while any additional family waits. | X1 |
| B2 | E2 | Admission identifies missing reviews by part using the protected activation and tier. | X2 |
| B3 | E3 | The Keeper projection preserves exact coverage identities and distinguishes an unavailable index. | X3 |

## Questions

- Which protected witness substitution is approved if the historical family is out of quota? Option A (default) would use existing authorized fallback families and retain outstanding coverage when none qualify. Option B would publish a separate protected update for new witness types.
- Which service is authorized to enforce the review refusal before GitHub queueing? Option A (default) would reuse the attended queue admission command and its checked Rust preflight. Option B would require a separately approved source-bound forge check. The historical review --gate checks beta. Settle the actual main admission caller and add its file to the card before dispatch.
