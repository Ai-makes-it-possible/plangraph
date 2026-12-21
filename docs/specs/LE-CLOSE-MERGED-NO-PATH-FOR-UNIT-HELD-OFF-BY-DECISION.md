# LE-CLOSE-MERGED-NO-PATH-FOR-UNIT-HELD-OFF-BY-DECISION

- plan_source. Supplied keeper digest for `plangraph:LE-CLOSE-MERGED-NO-PATH-FOR-UNIT-HELD-OFF-BY-DECISION`.
- base commit. `38e38aaee`.
- card SHA-256. 8cc96a707ddd8fa457f9704717a2e45c9c86e261ecccc1199f1503fd3a8170ba
- tree SHA-256. d91bbdb24b8222cd151a2a311e916882087861166cdb83686bfacf9e37f172cd
- evidence_after_deploy. Run a close preview for ROUTE-ORDER-D6804 using the D-7010 unit hold if still valid and applicable. Record the decision, host/unit pair and resulting close or exact blocker.

## Objective

Let an active, protected decision hold satisfy exactly the unit deployment obligation it names.

## Decision sources

D-6958, D-7010 and D-7014 describe the held review-probe deployment. A protected decision must explicitly name the normalized unit and its host scope, with activation or supersession resolving the hold. If the historical row lacks exact scope, routing must record an amendment before using it. This supplements the merge-close pending gate only. `src/plangraph/keeper/evidence.py::deploy_missing` and `src/plangraph/keeper/evidence_types.py::live_evidence_status` both use deploy evidence. Preserve that evidence contract and LE-DEPLOY-GUARD-CLOSED-UNBUILT.

## State and ownership

The protected decision row is the sole authority. A typed `decision_hold` receipt binds item, epoch, host, unit, decision and protected revision. Store it on the close event alongside the existing evidence as a distinct receipt field. Never construct a verified `kind: deploy` row from a hold. Pin successful hold observations for preview and recompute or reject them under the close transaction if the item, required pair, decision revision or activation changes. A later activation or withdrawal requires real deployment proof. Dry run displays the disposition without writing a receipt.

## Call paths

Bind the hold gate in the installed Keeper daemon ready hook and the native preview session. The Rust adapter wraps `src/plangraph/keeper/store_close.py::_deploy_pending`, calls the existing deployment calculation, and removes only pairs covered by a currently valid hold. Leave the generic live-proof check on its original input. Bind the verified coverage to the actual manual and automatic close transaction and close event. Surface proof kind and authority in preview, frozen report and scheduled response, including when another pair blocks closure. Update both existing report consumers of `rust/plangraph-cli/src/merge_close/deploy_scan.rs::held_pair`. Keep the local feeder `owner_hold` label distinct from a verified decision hold.

## Reuse

Reuse the canonical host/unit calculation and protected decision reader through the installed Rust daemon adapter. Address the known call paths `rust/plangraph-cli/src/keeper_policy/refresh_preview/report.rs:157` and `rust/plangraph-cli/src/merge_close.rs:211` through the same typed report projection.

## Tests

- E1 · new · `rust/plangraph-cli/tests/keeper_deploy_hold.rs` · `close_merged_records_verified_decision_unit_hold`. Exercise manual and automatic authenticated closes. Assert decision hold fields in preview, receipt and scheduled text, and inspect stored evidence for zero fabricated deploy rows.
- B1 · new · `rust/plangraph-cli/tests/keeper_deploy_hold.rs` · `invalid_hold_leaves_pending_and_valid_hold_cannot_prove_live`. Drive absent, mismatched, unprotected and withdrawn holds and a valid hold with an independent live-proof requirement. Assert both gates and the unaffected pair labels.

## Non-goals

Continue to require real active or successful-oneshot proof for deployed units. Unit installation and review policy remain separate.

## Acceptance

Run the card check using the installed Keeper daemon for manual and scheduled apply. Read back a canary hold and one live-proof refusal. Coordinate shared daemon hooks and report paths with the lane-classification item.

Update mapped reference docs and the capability entry, and add the item changelog fragment. Map new source in `docs-map.d/<fragment>.map`.
