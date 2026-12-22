# LE-UNREVIEWED-WORK-REACHES-THE-TRAIN

Prove counted independent review coverage for main-bound PRs

- plan_source. Supplied sb14-1102 item brief and the sb14f-1102 review order. Reviewed item specification SHA-256 57a18d8b2d76c121488a7c987c987ff19883e3c75710f3da4bc8c1a7ce5ee5a9.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 36e8a5eb2d742754fcf69f054f17b3ae1a4fd2dcae7859e41033169fb6960ac5
- tree SHA-256. 6abf5fcf3630d24f9f5c54ce13dba914fed9011112a7b9035ae911ba4dc914cf
- spec format. typed-facts
- evidence_after_deploy. Attach a reviewed main-bound PR's per-part report and Keeper review-missing output, showing admitted families, missing-item refusals and queue eligibility.

## Objective

Seat an available independent reviewer promptly and refuse queue admission until every part has its protected review coverage.

## Decision sources

D-7208 supplies the part-review scope. D-7221 supplies the historical two-family whole-range coverage requirement (CONTRIBUTING.md:268). Under D-7267 the train-cut target is superseded by the independent main PR and queue rules in `AGENTS.md`, with D-7266 for legacy tranches. Two reviewer families outside the writer families are required until T2 is enforced. After activation use one for normal parts and two distinct families for strict parts, with a delta vote for a strict fix tail. D-7340 defines the ordered eligible seat chain in `rust/worker-core/src/review_part_acceptance.rs::REQUIRED_LEGS`. Any change to witness eligibility requires protected policy approval.

## State and ownership

E1. Keep capacity waits attached to an identified review part/head with its eligible families and bounded retry state. Start one eligible available family before blocking for any remaining coverage. Receipt acceptance retains exact candidate binding, validated families per part, terminal disposition and strict delta scope. Cancellation or expiration releases capacity and records the missing reason. E2. At admission use fresh protected tiers and independent receipts, including integration scope, and report missing coverage per part. Reuse unchanged eligible receipts under the existing delta rules. E3. Coverage and Keeper review-missing share verified candidate and item bindings and report an unavailable index explicitly rather than converting it into no gaps.

## Call paths

- E1. Seat available independent families through `rust/pg-spawnd/src/review_part_families.rs::dispatch`.
- E2. After caller selection in Activation, the authorized main admission path applies protected tiers and verifies the exact candidate before enqueue. Expose the existing candidate verifier through `rust/plangraph-cli/src/fast_checks.rs`. Resolve the authoritative manifest and expected repository, protected base, PR head and item-to-part bindings from the approved candidate inputs. Bind the receipt to that identity and verify its manifest and patch digests and completed witnesses through the counted join. Keep `rust/plangraph-cli/src/review_part_report.rs::summarize` on the report side for part names and indices. Match those labels to the independently verified manifest for display. Every admission index and counted family comes from the validated join. The report's observed family list is diagnostic only. Recheck the exact candidate immediately before enqueue. Keep the legacy base skip scoped to legacy use.
- E3. Extend `rust/plangraph-cli/src/land/review_missing.rs::run` through its existing Keeper facts endpoint. A missing or incomplete index produces an explicit diagnostic. Update the report and admission documentation with the owner-bound invocation.

## Reuse

Use `rust/worker-core/src/review_part_acceptance.rs::validate_review_join_with_families` as the witness and counting authority. Its existing return is a join-wide union. Extend the shared evaluator behind it to expose passing families by manifest part and take protected thresholds for the new candidate-verification path. Preserve the existing two-seat default and return contract for current callers. Count only completed, passing, independently witnessed seats after the shared join checks. Refuse duplicate, reused-incompatible, failed, pending, unwitnessed, wrong-family and mismatched candidate evidence. The report supplies labels only. Retain the bounded admission behavior in `rust/pg-spawnd/src/review_part_families.rs::dispatch`.

## Tests

- X1. E1, changed. cargo target review_quota::one_eligible_family_starts_while_second_family_waits. Asserts B1's result. File `rust/pg-spawnd/tests/review_quota.rs` (changed). Test new. Use two fixture families, one unavailable. Assert immediate dispatch of the eligible family, no second-family false credit and supplement when capacity returns.
- X2. E2, changed. cargo target fast_checks_foreign_repo::merge_candidate::main_queue_review_names_uncovered_strict_parts. Asserts B2's result. File `rust/plangraph-cli/tests/fast_checks/merge_candidate.rs` (changed). Test new. After caller selection, drive the authoritative entry point with a forge request recorder. On a green head, feed raw report records that name enough families but have failed, pending, unwitnessed, writer-family or duplicate seats. Require zero enqueues. Require refusal for a different repository, item, protected base, head, manifest or patch. Include a split where the join-wide union has two families but a strict part has one. Verify protected T2 off/on, valid strict delta and integration coverage, and one enqueue for the exact valid candidate.
- X3. E3, changed. cargo target review_missing_cmd::review_missing_ranks_paths_and_matches_counted_seats_by_repository_head_and_item. Asserts B3's result. File `rust/plangraph-cli/tests/review_missing_cmd.rs` (changed). Test changed. Check real projections for missing coverage and index unavailable/recovery, exact repository/head/item and no stale evidence.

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

- Which already proposed admission contract is authoritative? The attended owner chooses one of the three routes in Activation or supplies the landed alternative. The decision must record its signature, caller and forge seam. Default is to keep activation blocked until that decision.
- Which protected witness substitution is approved when quota is exhausted? Option A (default) would use the protected fallback chain and keep outstanding proof pending. Option B would publish a protected change for another witness type.

## Activation

The current card forbids every implementation edit until an approved activation revision removes the temporary denial and enables the exact checks. The write set records the candidate scope for review.

The base candidate verifier in `rust/plangraph-cli/src/fast_check_lane_gate.rs::require_candidate` performs read-only checks. Three related specs propose different enqueue contracts. `docs/specs/LE-DEPLOY-GUARD-CLOSED-UNBUILT.md:29` proposes queue-admit with an explicit base. `docs/specs/LE-PARALLEL-LANDERS-VOID-EACH-OTHERS-GO-UNDER-STRICT-PROTECTION.md:25` proposes queue-admit with parts and acceptance inputs. `docs/specs/PIPELINE-REVIEW-CHOKE-POINTS.md:57` proposes queue-reviewed with a manifest and a managed queue owner. The queue owner, command signature and forge seam are open. Before dispatch, the attended owner must record one authoritative caller and signature, reconcile the other proposals, and revise the read and write sets and integration test invocation to match the landed implementation. The current scope owns the proposed candidate-verifier work only. It authorizes no enqueue adapter changes.
