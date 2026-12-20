# KEEPER-HYGIENE

- plan_source: Keeper item `plangraph:KEEPER-HYGIENE` (Keeper digest, D-5080 and D-5112, plangraph-data docs/plan/context/PLAN.md sections 4 and 6).
- base commit: `e75569ca3`.
- card SHA-256: `1b2aab28bf5d92142a5132f7c8001d85a5f8a9ce0033111a672b244d0fa8e5bd`.
- tree SHA-256: `f4684b5b3b54010b090f935a98cfa4f6751cc9e26e3dc1ffbbc52077aafd40e5`.
- evidence_after_deploy: Record a daily routing report and an approved fixture disposition with all named checks and distinguish refused items from completed cancellations.

## Objective

Report stale and twin Keeper items and require a recorded, verified disposition before a hygiene cancellation.

## Decision sources

The context plan H4 and its done criteria specify report-only classes for nonterminal items: stale after 30 days since last activity, normalized title twins and dead decision citations. Use Keeper activity timestamps, normalize case and whitespace for title suggestions within project, and compare typed decision references with the versioned rule index. An unavailable source yields an unknown check, never a clean finding. Daily routing status consumes the same JSON report. Keep D-7207 over the digest's older Python allowance (`rust/pg-ctx/src/main.rs::run`, `src/plangraph/keeper/store_read.py::snapshot`, plangraph-data docs/plan/context/PLAN.md H4 and section 6).

For a disposition require direct evidence that the item has no claim, run in the preceding 14 days, open PR, branch or lane, landed Plan-Item commit, protected gate or operator flag, or remaining dependents. Collect across registered repositories using existing scoped merge and lane facts plus Keeper state, with unavailable repos blocking approval. Allow a superseding rule or a named surviving twin whose done criteria cover the original, with any unique criteria already moved. Record concrete reference IDs and the approving routing D-id. A list-level approval may cover many rows and each row carries its own proofs (`rust/plangraph-cli/src/keeper_policy/lane_ancestry.rs`, `rust/plangraph-cli/src/keeper_policy/merge_refresh.rs`, `src/plangraph/keeper/store_verbs.py::_cancel`).

## State and ownership

Keeper stores one approved disposition per item and checked epoch plus item revision, facts fingerprint, reason, approver and timestamp. Use the native migration registry in IMPROVE-INVESTIGATION-RECORD. The report owns no lock or write. Approval verifies all sources, then records the exact scope. Cancellation rechecks changing repo and lane facts and takes the existing item write transaction to recheck state, claim, revision and dependency graph. Consume the disposition and write the normal cancel event in that transaction. A stale or incomplete proof requires another check. A retry after success returns the prior receipt; concurrent claims or graph changes cannot be cancelled with an earlier snapshot.

## Call paths

`pg-ctx lint` consumes authenticated read-only Keeper and repository inputs and emits stable class, key, finding and provenance fields. The installed Keeper cancellation handler enforces the required disposition for cancellation through the existing CLI and API routes. Port the cancellation capability from `store_verbs.py` to the native callback under D-7207 with deletions and one delegation line. Preserve existing transaction, state/epoch guards, audit event, waiver clearing and deliberate graph repairs for existing non-hygiene flows with typed authorized dispositions. Cover direct batch/import cancellation where reachable by an ordinary actor. A historical event replay can reconstruct state without asserting a new approval (`src/plangraph/keeper/store_verbs.py::cancel`, `src/plangraph/keeper/api_routes.py`, `rust/pg-ctx/src/nav/git.rs`).

## Reuse

Reuse the current Keeper snapshot, decision references, registry, merge index and lane authority. Feed routing's daily status with the one lint report and let the existing approval workflow own cancellations.

## Tests

- `keeper_lint_reports_each_class_without_mutation` drives the binary across 30-day boundary cases, project-local twins and confirmed dead/unknown decisions.
- `hygiene_cancel_requires_fresh_per_item_authority` exercises CLI and API with independent blockers for every required check, unavailable repository, unapproved D-id, category-only suggestions, twin criteria gaps and concurrent reclaim or new dependency. Validate ordinary authorized cancellation, event replay and duplicate retry.

## Non-goals

Age-based cancellation, bulk mutation from the lint command, automatic title deduplication or cancelling landed work.

## Acceptance

Run both card suites and capture one read-only daily report. For a live cancellation, record routing approval and the complete per-item proof, or report the specific blocker for each refused item.
