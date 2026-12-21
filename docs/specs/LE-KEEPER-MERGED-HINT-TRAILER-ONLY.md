# Distinguish Keeper trailer hints from verified delivery

plan_source — Supplied LE-KEEPER-MERGED-HINT-TRAILER-ONLY item contract for sb10-1102, ordered on 21 December 2026. D-6336 and D-6343.

base commit — `38e38aaee`

card SHA-256 — `ba771cf0eaa28d4ceecd33ec91e2c4acb4e7cdf54b24fa7012b4d40cf9e007a4`

tree SHA-256 — `5f6d4be21fc83118b26bef273f9da61e7fd3acb5f347796e0ddf01bad8c67db5`

evidence_after_deploy — Read the four incident keys through `rk.sh show`, capture the trailer-only label, subject and changed paths, and verify a spec-only claim through the normal Keeper door before releasing the test lease.

## Objective

Keep trailer-only landings visible for diagnosis while requiring verified delivery for merge claims and closure.

## Decision sources

`src/plangraph/keeper/context_sources.py::indexed_work` returns candidates from the default-branch index. `src/plangraph/keeper/store_context.py::ContextMixin::_indexed_delivery` promotes them without validating their paths, and `src/plangraph/keeper/store_context.py::ContextMixin::_stale_reason` promotes the first display candidate. Keep three facts distinct. A trailer is an item reference with subject and paths. A commit with a verified non-spec path can trigger the existing merged-code claim refusal. A verified completion requires an exact commit named by the done criteria or a landed PR with accepted done evidence for this item, plus the existing close evidence and authorization checks. A code-bearing trailer may require evidence before a claim while remaining a trailer-only hint in show and the stale-ready digest.

The December incident reopens the claim gap after the earlier lesson was folded into merge-close. `docs/specs/MERGE-CLOSE-DELIVERY-EVIDENCE-PER-ITEM.md` owns per-item attribution inside a merge. Apply that attribution to the claim gate as well. Top-level and nested docs-map changes are supporting metadata for claim purposes under the new incident. The existing classifier matches only generated top-level map fragments, so resolve Q2 before changing the shared predicate.

## State and ownership

Pin the candidate commit and repository to the index snapshot. Classify before selecting the most recent qualifying commit so a later spec landing cannot obscure earlier code. Cache only immutable attribution, keyed by repository and pinned revision, using the existing request and scan budgets. A missing diff or unavailable history produces a named unverified classification with the existing retry or audited stale-override rules. It grants neither a verified merge hint nor close authority. Keep the current decision-only delivery proof and open-PR refusal on their own evidence paths. Perform no Git I/O while holding the Keeper request lock. [src/plangraph/keeper/store_context.py::ContextMixin::_claim_guard, rust/plangraph-cli/src/keeper_policy/refresh_preview/python/delivery.rs::warm_delivery_classes]

## Call paths

- E1. Keeper show, brief and stale-ready digest. Use the daemon's existing Rust binding pattern for the shared candidate lookup and presentation. Preserve subject and changed paths for trailer-only rows. Update the frozen formatter through Rust-owned presentation data using the existing native binding, with no Python edits. Base entry points are `src/plangraph/keeper/store_read.py::show`, `src/plangraph/keeper/store_context.py::ContextMixin::_brief_context` and `src/plangraph/keeper/fmt.py::show_text`.
- E2. Keeper claim and claim-batch. Route both guard branches through classified delivery using `src/plangraph/keeper/store_context.py::ContextMixin::_claim_guard` and the native daemon binding. Spec-only candidates leave the item claimable when its other gates pass. A code-bearing candidate retains the evidence/submit refusal under the incident rule.
- E3. Keeper close-merged and replan. Use the same attribution on manual and automatic close and in the replan digest. `src/plangraph/keeper/store_waiver.py::close_merged` and `src/plangraph/keeper/store_close.py::close_merged_auto` retain their proof checks. A valid done-reference plus a disjoint diff still requires the item proof and disposition in Q1. Add the Plan-Item versus Part-Of rule to both writer skills and the unattended orchestration skill.

## Reuse

Extend the classifier in `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/delivery/classify.rs` from its existing parent module. Its current visibility permits the parent to bind the new callers. Reuse `rust/plangraph-cli/src/keeper_policy/deploy_snapshot/objects.rs::Objects::first_parent_diff` and `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/delivery.rs::bind_delivery_gate`. Keep the non-delivery diagnostics accessible for replan.

## Tests

- X1 · E1 · B1 · new · `rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon_tests.rs` · `keeper_show_and_stale_ready_label_unverified_trailers`. Serve via the native Keeper daemon with one irrelevant code trailer and one exact verified done reference. Assert subject and paths, no merged hint for the former, and a merge hint for the latter.
- X2 · E2 · B2 · new · `rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon_tests.rs` · `keeper_claim_ignores_spec_only_landings_for_single_and_batch`. Drive both commands with spec, changelog and docs-map-only commits, an older qualifying change shadowed by a newer spec landing, an unrelated item in a mixed merge, and an unavailable diff.
- X3 · E3 · B3 · new · `rust/plangraph-cli/src/keeper_policy/refresh_preview/scope/tests/delivery.rs` · `manual_and_automatic_close_share_item_delivery_proof`. Register X3 as a standalone Rust test in the existing delivery module. Initialize the embedded Keeper using the setup in `rust/plangraph-cli/src/keeper_policy/refresh_preview/scope/tests.rs:10`. Drive manual and automatic close on separate fixture items with a disjoint trailer commit and a matching commit with accepted done evidence. Verify replan receives only proven delivery and retains the trailer-only diagnostic. The card first requires X3 to appear in the test inventory, then executes it by its exact module-qualified name.

## Non-goals

The close authorization model, required reviewer count and plan event schema stay in their current ownership.

## Acceptance

B1 requires that only verified completion enters the merged hint. B2 requires both claim doors to admit spec-only items while preserving the code-delivery refusal and the existing non-delivery gates. B3 requires parity across close paths and a replan digest that does not treat a trailer as proof.

For implementation, record the deploy step in `changelog.d/le-keeper-merged-hint-trailer-only-followup.md`. The existing docs-map rules already cover the new paths. Run the card check command on the designated work host.

## Open questions

- Q1. What is authoritative for path relevance when there is no explicit file list in the done criteria? Options are an exact accepted done-evidence reference or the execution card's declared write scope as an additional path check. Default is to use accepted evidence or an exact done reference for the hint and retain the existing review and path-proof requirements for close. Do not infer relevant paths from prose.
- Q2. Does `docs-map.d/` mean all descendants or only generated rule fragments, as the existing merge-close predicate uses? Options are the full prefix in both callers or only the generated fragment shape in both callers. Default is the full prefix from the new incident, with fixtures for policy and inventory paths and explicit confirmation before changing automatic close.
