# LE-DECISION-ONLY-ITEM-CLOSE-PATH

- plan_source. Supplied keeper digest for `plangraph:LE-DECISION-ONLY-ITEM-CLOSE-PATH`.
- base commit. `38e38aaee`.
- card SHA-256. 334bcd0927d817b47cf739c994020c80d60a5d0b25a07d6d019771f66b2e8708
- tree SHA-256. 8e867b47d9af7faaa82e0d1a2209d2836c3cae7db41736eb257694919cf8b972
- evidence_after_deploy. Record a router canary closing an eligible declared setting directly from open and a protected decision closing a question through the selected answer workflow.

## Objective

Close authorized router-owned decision-only settings without a claim and use the existing answer path for owner questions.

## Decision sources

D-5955, D-6143 and D-6298 describe claim-free setting close. D-7360 adds the owner-question incident. Base Keeper define already accepts the explicit router declaration with tier none and decision-only evidence. Preserve that validation and test it through the real define entry point. `src/plangraph/keeper/store_decision_close.py::close_decision` verifies exact CLOSE and protected-ref proof but requires claimed or in-review state and pre-recorded decision evidence. The signed router-owned open setting path adds atomic evidence and done. Owner questions use the existing router-only `answer` operation (`src/plangraph/keeper/api_routes.py::_answer`, `src/plangraph/keeper/store_answer.py::answer`) and its protected Closes check.

## State and ownership

The existing authenticated Keeper store owns define and close. Only an owning router can close an explicitly declared tier-none setting from open without a claim. Direct close requires exact whole Closes and CLOSE tokens, a unique verified protected row and a current state/epoch digest. Do preflight ref reads outside the write lock, then verify the pinned proof and ownership under the lock. Use the store's normal transaction, live/deploy checks, append and projection primitives. Commit the evidence and done event together or roll back both. No claim is created. Keep existing claimed-route and operator-task rules. Return the existing receipt for an identical valid replay.

## Call paths

Implement the native mutation in the listed Rust module and bind it on the existing store’s `close_on_decision` method from `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/daemon.rs::ready`. The installed daemon already accepts native Keeper hooks via `deploy/systemd/plangraph-keeper.service:12`. Keep the existing CLI and HTTP surfaces, router authorization and retry semantics. Route ineligible legacy calls to the original method so their exact refusal continues; eligible open closes go through the Rust transaction. Keep define on the existing authenticated route. Add shared native proof validation and a separate entry for the trusted bare-token md-sync batch in LE-CLOSES-TOKEN-LEAVES-TIER-NONE-ITEMS-IN-REVIEW-AND-CLOSE-NEEDS-THREE-STEPS. Only that sync path may supply the bare-token proof. Document direct close and the existing question answer path in router-core.

## Reuse

Reuse `src/plangraph/keeper/store_decision_close.py::_row` and its protected-ref and row uniqueness checks through the installed daemon’s existing interpreter bridge. Reuse `src/plangraph/keeper/store_answer.py::answer` for questions. Keep the existing store’s proof, transaction and event boundary as the sole authority. The read-only Rust define preview is a caller for verification, not the writer.

## Tests

- E1 · new · `rust/plangraph-cli/tests/keeper_decision_close.rs` · `declared_router_setting_closes_directly_from_open`. Define through the normal boundary and close as the owning router with a protected row and no claim, then replay. Check exactly one evidence and close transition.
- B1 · new · `rust/plangraph-cli/tests/keeper_decision_close.rs` · `decision_close_reports_token_tier_and_refusals_and_routes_questions`. Cover missing row, missing token, mismatched key, wrong tier, non-default ref, unauthorized principal and the selected answer workflow. Assert refusals retain state.

## Non-goals

Grant no claim or close rights beyond explicitly declared decision-only settings and the existing answer authority.

## Acceptance

Run the card check against the installed native daemon with real Keeper backing, defined through the authenticated API. Record one real direct close and one question answer. Land this authority before the md-sync batch adapter or deliver both in the same reviewed scope.

Update mapped reference docs and the capability entry, and add the item changelog fragment. Map new source in `docs-map.d/<fragment>.map`.
