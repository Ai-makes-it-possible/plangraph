# KEEPER-HYGIENE

- plan_source: Keeper item `plangraph:KEEPER-HYGIENE` (Keeper digest, D-5080 and D-5112, plangraph-data docs/plan/context/PLAN.md sections 4 and 6).
- base commit: `e75569ca3`.
- card SHA-256: `b08807b77f975300d8c962615339291ced69fd6c6a3140a614818419555786c1`.
- tree SHA-256: `99e88e9ee04b7829ba76ede66dab91b5fca630757e348154b241140244a04397`.
- evidence_after_deploy: Record a daily routing report and an approved fixture disposition with all named checks and distinguish refused items from completed cancellations.

## Objective

Report stale and twin Keeper items and require a recorded, verified disposition before a hygiene cancellation.

## Decision sources

The context plan H4 and its done criteria specify report-only classes for nonterminal items: stale after 30 days since last activity, normalized title twins and dead decision citations. Use the latest Keeper activity timestamp per item, falling back to its update or creation timestamp only when the complete activity index has no entry. Normalize case and whitespace for title suggestions within project. Read typed decision references from each snapshot item's `evidence[]` records with `kind == "decision"` and `ref.id` a validated decision ID. Produce a versioned rule index in the installed Keeper hygiene input handler from the configured decisions checkout and the existing `DecisionsAdapter::snapshot` and strict decision-book read. Include `decision_revision` (full pinned source revision), `decision_index_complete` (boolean), and `decision_ids` (array of canonical IDs). Treat an absent ID as dead only when the strict source returned a complete index at that revision. The snapshot's display-only `decision_text` map cannot prove completeness (`src/plangraph/keeper/snapshot_filter.py::_full`, `src/plangraph/keeper/evidence_decisions.py::DecisionsAdapter`, `src/plangraph/keeper/store_read.py::_decision_text`). An unavailable source yields an unknown check, never a clean finding. Daily routing status consumes the same JSON report. Keep D-7207 over the digest's older Python allowance (`rust/pg-ctx/src/main.rs::run`, `src/plangraph/keeper/store_read.py::snapshot`, plangraph-data docs/plan/context/PLAN.md H4 and section 6).

For a disposition require direct evidence that the item has no claim, run in the preceding 14 days, open PR, branch or lane, landed Plan-Item commit, protected gate or operator flag, or remaining dependents. Collect across registered repositories using existing scoped merge and lane facts plus Keeper state, with unavailable repos blocking approval. Allow a superseding rule or a named surviving twin whose done criteria cover the original, with any unique criteria already moved. Record concrete reference IDs and the approving routing D-id. A list-level approval may cover many rows and each row carries its own proofs (`rust/plangraph-cli/src/keeper_policy/lane_ancestry.rs`, `rust/plangraph-cli/src/keeper_policy/merge_refresh.rs`, `src/plangraph/keeper/store_verbs.py::_cancel`).

## State and ownership

Keeper stores one approved disposition per item and checked epoch plus item revision, facts fingerprint, reason, approver and timestamp. Land IMPROVE-INVESTIGATION-RECORD first. Extend its native registry with the next numbered migration step. The report owns no lock or write. Approval verifies all sources, then records the exact scope. Cancellation rechecks changing repo and lane facts and takes the existing item write transaction to recheck state, claim, revision and dependency graph. Consume the disposition and write the normal cancel event in that transaction. A stale or incomplete proof requires another check. A retry after success returns the prior receipt; concurrent claims or graph changes cannot be cancelled with an earlier snapshot.

## Call paths

`pg-ctx lint --project PROJECT` calls the installed `plangraph keeper-policy hygiene-input --project PROJECT` as a bounded subprocess using its current session environment and separate argv elements. The native subcommand uses `feeder::SlowKeeper` (implemented in `feeder/adapters.rs`) and the normal authenticated read session to call `hygiene-input?project=PROJECT` (GET). The server returns one versioned JSON bundle with snapshot item rows, `activity` keyed by item with latest UTC timestamp, pinned decision index and source completeness. The subcommand returns the body to pg-ctx. pg-ctx owns report classification and rendering. It neither loads credentials into its own data model nor falls back to a local snapshot after a failed authenticated read.

Use one discriminator: any requested transition of an existing, nonterminal item to `cancelled` is a live cancellation. It requires a current stored disposition regardless of entry point or caller reason. Resolve the disposition by item key, current epoch and revision. Direct `pg cancel` and HTTP `cancel` go through `Store.cancel`; the `apply_ops` cancel op goes through `store_ops.py` directly to `Store._cancel`; both paths reach the same native port and require the same pre-recorded proof. The CLI and batch payloads keep their existing shape. Existing state-edit, import and replay are differentiated by server path and state, never caller prose. Historical event replay or import of a previously cancelled row during admin bootstrap may reconstruct history, while importing or editing an already-present live row into cancelled must be refused unless run through the disposition-checked cancellation command. The router-only `set_legacy_state` must continue refusing terminal targets. Port the cancellation capability from `store_verbs.py` under D-7207 using deletions plus one native delegation line, preserving the existing write transaction, state/epoch guard, audit event and waiver clearing. Use the existing batch preview harness to check the disposition without consuming it. For a protected item with live dependents, record the refusal; it cannot be brought into the hygiene path by embedding a D-id in the reason (`src/plangraph/keeper/store_verbs.py::cancel`, `src/plangraph/keeper/api_routes.py`, `rust/pg-ctx/src/nav/git.rs`).

## Reuse

Reuse the current Keeper snapshot, decision references, registry, merge index and lane authority. Feed routing's daily status with the one lint report and let the existing approval workflow own cancellations.

## Tests

- `keeper_lint_reports_each_class_without_mutation` drives the binary across 30-day boundary cases, project-local twins and confirmed dead/unknown decisions.
- `hygiene_cancel_requires_fresh_per_item_authority` exercises CLI and API with independent blockers for every required check, unavailable repository, unapproved D-id, category-only suggestions, twin criteria gaps and concurrent reclaim or new dependency. Validate ordinary authorized cancellation, event replay and duplicate retry.

## Non-goals

Age-based cancellation, bulk mutation from the lint command, automatic title deduplication or cancelling landed work.

## Acceptance

Run both card suites and capture one read-only daily report. For a live cancellation, record routing approval and the complete per-item proof, or report the specific blocker for each refused item.

## Review r1 muse

PATH. Lint now uses the existing authenticated Keeper transport through a named Rust command. The cancellation rule covers both direct and batch callers with one shared guard. SOURCE. The H4 criteria are included above, and dead citations use typed evidence plus a complete pinned decision index. SCOPE. The migration extends the registry after its predecessor.
