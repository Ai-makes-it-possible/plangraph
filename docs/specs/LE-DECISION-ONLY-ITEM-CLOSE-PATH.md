# LE-DECISION-ONLY-ITEM-CLOSE-PATH

- plan_source. Supplied keeper digest for `plangraph:LE-DECISION-ONLY-ITEM-CLOSE-PATH`.
- base commit. `38e38aaee`.
- card SHA-256. 8517b06f083ae84c884ff777db6aabb9e7f9b5f52004b80555d122b475dea571
- tree SHA-256. 8d14fb47c70c996e7c7393a34263f6e41d3fe455f06bac97e9bb266cd0f9f983
- evidence_after_deploy. Record a router canary closing an eligible declared setting directly from open and a protected decision closing a question through the selected answer workflow.

## Objective

Close authorized router-owned decision-only settings without a claim and use the existing answer path for owner questions.

## Decision sources

D-5955, D-6143 and D-6298 cover the setting-close case. The D-7360 incident adds owner questions. Main already exposes a router-only `src/plangraph/keeper/store_answer.py::answer` that closes an active question or decision with a matching protected Closes entry. The reported incident took the distinct close route. Main's `src/plangraph/keeper/store_decision_close.py::close_decision` has exact CLOSE and protected-ref proof but retains claimant and declaration gates. Extend only the declared setting path and document the question policy explicitly.

### Open questions

- Q1. Which command is the supported question close? Default: route it through existing Keeper `answer` MCP tool with answer text and protected Closes proof. Alternative: authorize a `close --decision-ref` alias invoking that same answer transition with an explicit answer source.
- Q2. Where will the claim-free authorization run? Default: apply it in the native Keeper mutation port as a prerequisite. Alternative: authorize a compatibility cutover separately. The authoritative define/close caller paths must be verified and added before dispatch.

The defaults below the choices are proposals for the driver. Confirm them before dispatch and update affected paths if the selected option changes the interface.

## State and ownership

The define request persists `review_tier: none` and `evidence_kinds: [decision]` for explicitly declared decision-only settings. The close transaction checks router ownership and exact key naming in Closes and CLOSE, validates the protected default ref and records decision evidence and done together, without creating an epoch or claim. Preserve digest revalidation and existing epoch rules for claimed routes. Retain existing legacy declared-item compatibility, operator-task restrictions and live/deploy gates.

## Call paths

E1. Extend the authoritative define and close operation to use the shared native policy after Q2, across pg CLI and HTTP. B1. Give one actionable refusal naming the missing token, tier, proof or claim where applicable. Router-core documents declaration and close proof, with a separate command for owner-question answers. Share verified evidence and mutation semantics with LE-CLOSES-TOKEN-LEAVES-TIER-NONE-ITEMS-IN-REVIEW-AND-CLOSE-NEEDS-THREE-STEPS.

## Reuse

Use the protected row fetch and existing decision proof semantics in `src/plangraph/keeper/store_decision_close.py:25`; use the public answer operation for question transitions. The Rust define preview in `rust/plangraph-cli/src/keeper_define.rs::run_compat` is a read-only client and cannot grant authority.

## Tests

- E1 · new · `rust/plangraph-cli/tests/keeper_decision_close.rs` · `declared_router_setting_closes_directly_from_open`. Define through the normal boundary and close as the owning router with a protected row and no claim, then replay. Check exactly one evidence and close transition.
- B1 · new · `rust/plangraph-cli/tests/keeper_decision_close.rs` · `decision_close_reports_token_tier_and_refusals_and_routes_questions`. Cover missing row, missing token, mismatched key, wrong tier, non-default ref, unauthorized principal and the selected answer workflow. Assert refusals retain state.

## Non-goals

Grant no claim or close rights beyond explicitly declared decision-only settings and the existing answer authority.

## Acceptance

Run the card’s `check_cmd` and require each named case to run and pass. Record the live evidence listed above.

Schedule this authority before the sync-orchestration item if they are separate work packets.

Update the mapped reference docs and the capability entry, and add the item changelog fragment. Map new source in `docs-map.d/<fragment>.map`.
