# LE-UNREVIEWED-WORK-REACHES-THE-TRAIN

Prove counted independent review coverage for main-bound PRs

- plan_source. Supplied sb14-1102 item brief and the sb14f-1102 review order. Reviewed item specification SHA-256 57a18d8b2d76c121488a7c987c987ff19883e3c75710f3da4bc8c1a7ce5ee5a9.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 605e26c8114f4106d1ef68a72bdf393b7ca75d4b1ce4213c4328424f54190efe
- tree SHA-256. 1966d365b63af2f47d5313e38e66d95f8a2eba86121a1dbe6aa0eeb182dd80ac
- evidence_after_deploy. Attach a reviewed main-bound PR's per-part report and Keeper review-missing output, showing admitted families, missing-item refusals and queue eligibility.

## Objective

Seat an available independent reviewer promptly and refuse queue admission until every part has its protected review coverage.

## Decision sources

D-7208 supplies the part-review scope. D-7221 supplies the historical two-family whole-range coverage requirement (CONTRIBUTING.md:268). Under D-7267 the train-cut target is superseded by the independent main PR and queue rules in `AGENTS.md`, with D-7266 for legacy tranches. Two reviewer families outside the writer families are required until T2 is enforced. After activation use one for normal parts and two distinct families for strict parts, with a delta vote for a strict fix tail. D-7340 defines the ordered eligible seat chain in `rust/worker-core/src/review_part_acceptance.rs::REQUIRED_LEGS`. Any change to witness eligibility requires protected policy approval.

## State and ownership

E1. Keep capacity waits attached to an identified review part/head with its eligible families and bounded retry state. Start one eligible available family before blocking for any remaining coverage. Receipt acceptance retains exact candidate binding, counted family and claimed disposition. Cancellation or expiration releases capacity and records the missing reason. E2. At admission use fresh protected tiers and independent receipts, including integration scope, and report missing coverage per part. Reuse unchanged eligible receipts under the existing delta rules. E3. Coverage and Keeper review-missing share effective bindings and report an unavailable index explicitly rather than converting it into no gaps.

## Call paths

- E1. Seat available independent families through `rust/pg-spawnd/src/review_part_families.rs::dispatch`.
- E2. In the authorized main queue-admit Rust caller, verify protected tier and counted families for the candidate head/base and integration scope before enqueue. Expose the existing candidate verifier through a crate-visible entry in `rust/plangraph-cli/src/fast_checks.rs`, then call it from the Rust queue caller. Extend the verifier to read the same scoped part proof as the existing `plangraph review --report` path. Share a crate-visible reader from `rust/plangraph-cli/src/review_part_report.rs` through its declaring review module. Keep any legacy base skip scoped to legacy use. The main caller passes the verified candidate identity and rechecks it immediately before enqueue. The historical beta review gate remains separate.
- E3. Extend `rust/plangraph-cli/src/land/review_missing.rs::run` through its existing Keeper facts endpoint. A missing or incomplete index produces an explicit diagnostic. Update the report and admission documentation with the owner-bound invocation.

## Reuse

Use `rust/pg-spawnd/src/review_part_families.rs::dispatch`, `rust/worker-core/src/review_part_acceptance.rs::validate_review_join_with_families`, and the choke-point and tranche behavior in `docs/specs/PIPELINE-REVIEW-CHOKE-POINTS.md` and `docs/specs/COMBINED-RANGE-REVIEW-GATE-ON-ALPHA.md`. Carry forward the independent scope and reject inaccurate witness claims.

## Tests

- X1. E1, changed. cargo target review_quota::one_eligible_family_starts_while_second_family_waits. Asserts B1's result. File `rust/pg-spawnd/tests/review_quota.rs` (new). Use two fixture families, one unavailable. Assert immediate dispatch of the eligible family, no second-family false credit and supplement when capacity returns.
- X2. E2, changed. cargo target fast_checks_foreign_repo::merge_candidate::main_queue_review_names_uncovered_strict_parts. Asserts B2's result. File `rust/plangraph-cli/tests/fast_checks/merge_candidate.rs` (new). Drive the actual main queue-admit entry point and use a forge request recorder. With ready CI and a candidate receipt, verify it refuses named uncovered parts under protected T2 off/on before any enqueue. Eligible receipts count against exact head, strict delta and integration scope. Advance the protected base or PR head and require refusal without an enqueue.
- X3. E3, changed. cargo target review_missing_cmd::review_missing_ranks_paths_and_matches_counted_seats_by_repository_head_and_item. Asserts B3's result. File `rust/plangraph-cli/tests/review_missing_cmd.rs` (changed). Check real projections for missing coverage and index unavailable/recovery, exact repository/head/item and no stale evidence.

## Non-goals

The old train and new alpha/beta intake stay retired. Incidents already owned by the review choke-point fixes retain those owners.

## Acceptance

After activation, pass the exact Rust selections below and demonstrate one main-bound PR whose report binds each part including strict fixes and integration to counted eligible families. Keeper review-missing must return data for that repository under the normal index path.

- `cargo nextest run --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test review_quota --no-tests=fail -E 'test(=one_eligible_family_starts_while_second_family_waits)'`
- `cargo nextest run --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test fast_checks_foreign_repo --no-tests=fail -E 'test(=merge_candidate::main_queue_review_names_uncovered_strict_parts)'`
- `cargo nextest run --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test review_missing_cmd --no-tests=fail -E 'test(=review_missing_ranks_paths_and_matches_counted_seats_by_repository_head_and_item)'`

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | An eligible family is seated promptly while any additional family waits. | X1 |
| B2 | E2 | Admission identifies missing reviews by part using the protected activation and tier. | X2 |
| B3 | E3 | The Keeper projection preserves exact coverage identities and distinguishes an unavailable index. | X3 |

## Questions

- Which current queue owner can bind this check to every main admission? Option A (default) would use the queue-admit prerequisite and attest the attended caller's verified path. Option B would supply a source-bound forge check and a revised card before dispatch.
- Which protected witness substitution is approved when quota is exhausted? Option A (default) would use the protected fallback chain and keep outstanding proof pending. Option B would publish a protected change for another witness type.

## Activation

The current card forbids every implementation edit until an approved activation revision removes the temporary denial and enables the exact checks. The write set records the candidate scope for review.

The base has a read-only candidate verifier at `rust/plangraph-cli/src/fast_check_lane_gate.rs::require_candidate`. It does not enqueue. `docs/specs/LE-DEPLOY-GUARD-CLOSED-UNBUILT.md` owns the proposed main queue-admit entry point in `rust/plangraph-cli/src/land/cli.rs`. The current attended procedure owns the enqueue operation. Before dispatch, the owner must record the active admission caller and land the Rust queue-admit prerequisite, or authorize and scope a different caller in a revised card. The listed queue caller is the default after that prerequisite, not a live entry point on the base. Replace the deliberate failing card command with the exact Rust checks below when that decision is recorded.
