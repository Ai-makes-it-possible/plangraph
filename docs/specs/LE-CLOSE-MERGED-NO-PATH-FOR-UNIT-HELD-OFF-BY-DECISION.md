# LE-CLOSE-MERGED-NO-PATH-FOR-UNIT-HELD-OFF-BY-DECISION

- plan_source. Supplied keeper digest for `plangraph:LE-CLOSE-MERGED-NO-PATH-FOR-UNIT-HELD-OFF-BY-DECISION`.
- base commit. `38e38aaee`.
- card SHA-256. 9eee3013015bada529d1716a5fd59c47dd15ddc907ec4c235462323f43efdaf5
- tree SHA-256. 65fd7cccd92cb92c803a3b8a67b1464949355dfc0a3c1ff0468ae9b4696ce334
- evidence_after_deploy. Run a close preview for ROUTE-ORDER-D6804 using the D-7010 unit hold if still valid and applicable. Record the decision, host/unit pair and resulting close or exact blocker.

## Objective

Let an active, protected decision hold satisfy exactly the unit deployment obligation it names.

## Decision sources

D-6958, D-7010 and D-7014 describe the held review-probe deployment, whose role in route order is documented by the route-order spec for D-6804. `src/plangraph/keeper/store_close.py::_deploy_pending` owns the authoritative proof check. `rust/plangraph-cli/src/merge_close/deploy_scan.rs::held_pair` is a report-side helper for the local feeder hold. Keep that diagnostic distinct from verified evidence. Extend the mapped deploy contract while preserving LE-DEPLOY-GUARD-CLOSED-UNBUILT for every applicable pair without an active decision hold.

### Open questions

- Q1. How should existing decisions authorize a typed hold? Default: the protected decision reader verifies an exact unit and applicable host scope, with an explicit amendment if the historical row cannot be represented exactly. Alternative: approve a typed backfill mapping bound to the protected row revision. Confirm the row and syntax before dispatch.
- Q2. Which path consumes the proof transactionally? Default: the native Keeper deploy-evidence port is a prerequisite and owns submission, close and removal. Alternative: authorize a separate compatibility cutover. Record that port’s verified write paths before dispatch.

The defaults below the choices are proposals for the driver. Confirm them before dispatch and update affected paths if the selected option changes the interface.

## State and ownership

A persisted receipt binds the item, host, unit, decision, relevant protected revision and deployment obligation. Enforce exact normalized identifiers, current authority and an active hold at evidence admission and close. Retry the same receipt idempotently. A subsequent activation or superseding decision invalidates hold coverage for future closes and requires a real deploy readback. Close receipts preserve the historical proof and its type.

## Call paths

E1. Submit a typed hold through the normal evidence boundary, verify against the protected decision source, then use it in manual and scheduled close before `deploy_pending` is decided. B1. Report held pairs with their authority and keep mismatched or expired pairs pending. Classify a hold once in the policy and show the result in the Rust scheduled report.

## Reuse

Reuse the canonical host/unit requirements from the existing deploy snapshot, protected row and supersession semantics from the decision adapter, and the merge-close report renderer. Keep `rust/plangraph-cli/src/merge_close/deploy_scan.rs::held_pair` for its established feeder reporting behavior.

## Tests

- E1 · changed · `rust/plangraph-cli/tests/merge_close.rs` · `close_merged_records_verified_decision_unit_hold`. Exercise manual and automatic close with valid hold and active DEPLOY controls. Assert a hold proof kind and current decision ref, plus untouched coverage for other pairs.
- B1 · changed · `rust/plangraph-cli/tests/keeper_merge_refresh/deploy_snapshot.rs` · `decision_hold_mismatch_or_activation_leaves_deploy_pending`. Drive the existing snapshot fixture with no hold, wrong unit, wrong host, unprotected row and later activation. Assert each affected pair remains pending.

## Non-goals

Continue to require real active or successful-oneshot proof for deployed units. Unit installation and review policy remain separate.

## Acceptance

Run the card’s `check_cmd` and require each named case to run and pass. Record the live evidence listed above.

Coordinate the shared close receipt with the lane-classification and reconcile-unit items. Their reasons and proof types must remain independently readable.

Update the mapped reference docs and the capability entry, and add the item changelog fragment. Map new source in `docs-map.d/<fragment>.map`.
