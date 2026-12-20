# KEEPER-MERGED-OPEN-RECONCILE-TIMER

- plan_source: Keeper item `plangraph:KEEPER-MERGED-OPEN-RECONCILE-TIMER` (Keeper digest, D-6710, D-6711, D-6713 and D-6716).
- base commit: `e75569ca3`.
- card SHA-256: `03d14792ae59403397983c3eed83cfffaff2397d76fca25fd2fe0afbe7ae74e3`.
- tree SHA-256: `227af12c258b7394f0b2aa53997fa14ef047e0ec9b2752c546e965d3a724c08f`.
- evidence_after_deploy: Record timer activation and successive invocation IDs, complete proposal batches, routing dispositions, alert raise and clear, and a final zero merged-open count.

## Objective

Verify the deployed hourly reconcile pass delivers one proposal batch to routing and raises a Keeper alert after two consecutive successful nonzero passes.

## Decision sources

The hour schedule, persistent catch-up, one-shot unit and manifest are already present. A complete preview yields exactly one JSON batch with the count, refusal counts and proposed CLOSE, SLICE-OPEN and RESCOPE rows. `deploy_pending` and `seats_missing` are counted for later action. A pending refresh preserves the previous proposal file and is not a complete pass. The existing Keeper watcher owns the nonzero streak and opens `merged_open_reconcile` on the second completed nonzero; a completed zero clears it (`deploy/manifest.toml:222`, `deploy/systemd/pg-reconcile-merged.timer:5`, `rust/plangraph-cli/src/merge_close.rs::reconcile_with`, `src/plangraph/keeper/store_support.py:246`, `docs/KEEPER.md:378`).

## State and ownership

The keeper host's approved deploy owner verifies that the user timer is active and the current one-shot invocation writes a fresh watcher file. Routing reads each batch from the journal or the latest file, deduplicates by unit invocation and records a disposition for every reported refusal. The current landing authority is the protected merge queue and Keeper automatic close from landed evidence, under the attended operating model's Integration and landing section. The digest's historic per-pass GO language supplies no authority to apply closes from this timer. Routing owns remaining scope/triage decisions. Persist a failure or pending result as an observation with its invocation, leaving the previous valid batch distinguishable (`skills/attended-implementer/references/operating-model.md:195`, `docs/KEEPER.md:382`).

## Call paths

Read unit status, structured journal output, the latest watcher JSON and the Keeper alert. Trigger an approved first-run dry run if a fresh scheduled pass is absent. Compare item state before and after the watcher using the apply-free contract, allowing separately attributed automatic close events (`deploy/manifest.toml:226`, `rust/plangraph-cli/src/merge_close.rs::reconcile`).

## Reuse

Use the installed timer, state file, existing Keeper alert and current routing intake. D-7207 leaves the existing Python bridge unchanged.

## Tests

Run the existing Rust `merge_close` integration suite for proposal and unit checks. The restart suite exercises preserving the prior result while refresh is incomplete. Production receipts verify the currently deployed instance, including count zero after routing disposition.

## Non-goals

A second timer, an apply flag, a forced close, or a new Keeper mutation. Record a defect as a separate scoped fix if the deployed checks fail.

## Acceptance

Run the card check. Verify complete hourly batches and an alert transition on observed passes or an isolated staging sequence. Verify a complete production pass with zero merged-open and provide routing receipt references.
