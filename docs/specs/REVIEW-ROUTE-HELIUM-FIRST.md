# REVIEW-ROUTE-HELIUM-FIRST

- plan_source. D-7366 option b, with the D-7362 and D-7363 review preference SHA-256 72e920ced3853c6cb7dbdfb7a3df12f1b250f70fb834c5186581c7961448ff9c
- base commit. c8f476826839f2c6e1cbace480d9cfa4bcadbe2b
- card SHA-256. 2e8cbf6142c4bd748f0719eeb504bfbf4a36d0a7863e9d7cab49fddae2775db5
- tree SHA-256. fca7005ed1f82b2381dd3bc1f6e615fe3adb134c3939ea1779fa1582181fd138
- evidence_after_deploy. Record the landed candidate head, ordinary and protected preview receipts, the launch attempt order, and the queued fallback check and CI receipt.

## Objective

Prefer Gemini Helium high, Muse Ember at max effort, SubQ, then Sonnet among admitted ordinary native review seats while preserving protected precedence and queued fallback.

## Decision sources

- The plan digest covers the supplied decision summary in the header, through “review preference” and its trailing newline. D-7366 option b assigns the Helium priority change and selector-refusal regression to this item.
- The header pins the published main snapshot used for design review. The implementation base is pending the landing of the T8 replay in PR #1539. The published replay at `25a1714c1` supplies the T8-only files marked in the tree. Its `src/plangraph/config/spawner-review-order.json:4` leads with Hydrogen and `rust/pg-spawnd/src/seat_admission.rs:245–259` recognizes only the existing missing-leg diagnostic during queued reroute. The card lists every T8-only path as a required read so readiness rejects a base with missing files. Its check command verifies those paths are tracked before invoking Cargo. Before dispatch, pin the landed main commit in the header, recheck the full card scope and baseline assertions at that commit, restore the ancestry smoke check and refresh the digests.
- The T8 Hydrogen-first catalog is the prerequisite for the ordinary native order. This item supersedes the ordinary native first-seat preference in `docs/specs/REVIEW-ORDER-HYDROGEN-MUSE-SUBQ.md:11,16` when Helium-first routing lands. Catalog ownership stays with the same registry and Rust renderer. Carry forward the sibling item's Kimi scope and the Python cutover dependency at lines 18–24. Sequence any remaining edits in the sibling's overlapping paths and carry the Helium-first preference forward in that follow-up.
- Preserve planner precedence when its smart order is disabled. `src/plangraph/planner/routing.py:478–481,550–553` protects the exact `auth` and `secrets` tags, explicit or inferred from the card and comparison paths, and verified train-delta documents as defined by `src/plangraph/planner/route_policy.py::train_delta_document`. `src/plangraph/planner/seats.py::uses_smart_review` also disables smart order for `witness_required`, D-6804, or a normalized writer set containing OpenAI and no Anthropic. High or critical risk and unrelated tags still feed the existing admission and coverage rules at `routing.py:497,779–782`.
- Use `rust/worker-core/src/review_part_acceptance.rs::REQUIRED_LEGS` for required coverage and `src/plangraph/spawner/gateway_witness.py::witness_gate_legs` for the witness boundary. Preserve the existing large-context SubQ precedence at `src/plangraph/planner/routing.py:476,759–763` above the window in `src/plangraph/planner/readiness.py:27`.

## State and ownership

The native selector owns ranking and serving identity within the admitted plan. Register `agy-gemini-helium-high` separately for review. Keep Hydrogen in the registry and on implementation routes. Bind the serving ID consistently across the selected leg, ordered legs, coverage, candidate rows and admission bounds. Keep the planner's existing AGY quota identity. Existing admission owns reservations, waits and releases. The supervisor owns fallback and attempt records.

## Call paths

- E1. Start at `rust/pg-spawnd/src/placement.rs::route`. Apply the planner predicate above before native Muse insertion and `cli_review::select`. Resolve the same writer sources as `src/plangraph/spawner/service.py:313–322`, including explicit families, the reviewed run and the reviewed head. Reuse `rust/pg-spawnd/src/launch_writers.rs::prepare_writers` and the canonical family mapping in `rust/worker-core/src/writer_families.rs::keeper_family_table` using the existing adapter. Keep the planner's refusal for unresolved writer identities from `src/plangraph/planner/seats.py::writer_parts` and `src/plangraph/review/family.py::writer_key`. Use `rust/pg-spawnd/src/prompt_git.rs::collect_diff` for the bounded comparison and match `src/plangraph/routing_support/risk.py::propose_risk_tags` for path inference. Preserve the admitted order when the comparison is unavailable.
  Preserve existing privacy eligibility and the separate large-context, required-pair, review-part and explicit-seat constraints. Apply protected precedence to explicit Helium pins. Keep witness-capable legs as ordering boundaries across Muse insertion, health demotion and launch fallthrough. Apply catalog rank and bind Muse max within admitted ordinary candidates. Keep writer snapshots and diagnostics intact. Preserve the candidate join used by `rust/pg-spawnd/src/attempt_outcome.rs::project` and `rust/pg-spawnd/src/route_utility_shadow.rs::line`.
- E2. Use `rust/pg-spawnd/src/review_route.rs::select`, re-exported by `rust/pg-spawnd/src/cli_review.rs`, for both `agy-cli` and `claude-cli`. Keep the current Parameter refusal and “no admitted CLI review leg” diagnostic. Return the same refusal kind with “<selector> would place an unwitnessed review leg ahead of a witness-capable leg” or “<selector> would change the first leg of a protected review route” for those cases. Use the first eligible candidate within the permitted order.
- E3. Expose the alias through `rust/pg-spawnd/src/leg_ref.rs::AdapterCatalog` for review only. In `rust/pg-spawnd/src/launch.rs::LaunchAdapter::request_for_launch`, use the existing Hydrogen template for Helium and bind only the exact model argument before launch. Retain the existing quota key. Keep the guarded ordering in `rust/pg-spawnd/src/spawn.rs::spawn` on host fallthrough.
- E4. Change the registry's ordinary native ordering and regenerate the packaged projection with `pg-spawnd render-review-order catalog/ai-registry.json` via `rust/pg-spawnd/src/review_order_catalog.rs::execute`. Preserve required ranks and coverage. Keep the frozen planner's consumers of the shared catalog compatible.
- E5. Use `rust/pg-spawnd/src/seat_admission.rs::admit` to classify the three exact selector-availability diagnostics only during queued reroute. Return the existing `seat_leg_limited` refusal and reuse `admit_review_route` and `rust/pg-spawnd/src/seat_fallback.rs::start_seats` to reach the weak pair when fallthrough is allowed. Preserve the original diagnostics on initial selection and propagate unrelated Parameter refusals. Check the queue deadline before classifying a reroute response.

## Reuse

Extend the existing selector and its catalog renderer, and put the shared guard in the selector's module. Reuse `muse_route::extend_route`, `review_health::demote`, the AGY launch template, and the queue's existing reservation and fallback handling. Keep the existing review-route tests when moving them into the dedicated test module. Map the new guard and test files to `docs/routing.md` using the two source-keyed docs-map fragments in the card.

## Tests

- X1. E1, changed. cargo target pg-spawnd::cli_review::route::tests::ordinary_review_prefers_helium_then_muse_then_subq_then_sonnet. Asserts B1's exact order and Muse max on an initially differently ordered plan. Include otherwise eligible cards with high or critical risk, an unrelated risk tag, and OpenAI alongside Anthropic. Assert the existing admission coverage in the risk cases.
- X2. E1, changed. cargo target pg-spawnd::cli_review::route::tests::guarded_review_and_health_keep_planner_order. Asserts B2's precedence for each planner guard and the separate route constraints, including explicit Helium pins. Exercise both sensitive tags, a verified train delta, required witness, D-6804, OpenAI alone and OpenAI with another non-Anthropic family. Keep witness precedence through selection and health demotion.
- X3. E1, changed. cargo target pg-spawnd::placement::validation_tests::route_keeps_planner_order_for_sensitive_or_unreadable_diff. Asserts B2's ordinary order on a readable clean comparison and admitted order on inferred sensitive or unreadable comparisons through placement. Exercise writer aliases and families resolved from a reviewed run or a head, with an OpenAI-only case and an OpenAI plus Anthropic control.
- X4. E1, changed. cargo target pg-spawnd::muse::tests::native_muse_does_not_cross_witness_precedence. Asserts B2's witness ordering through native Muse insertion.
- X5. E2, changed. cargo target pg-spawnd::cli_review::route::tests::cli_selectors_preserve_witness_and_protected_precedence. Asserts B3's exact Parameter diagnostics for each applicable guard and keeps the missing-leg control for both selectors.
- X6. E3, changed. cargo target pg-spawnd::launch::tests::helium_review_launch_keeps_agy_quota_and_binds_exact_model_arg. Asserts B5's review-only alias, the actual Helium model argument without rewriting unrelated arguments, the Hydrogen planner quota key and the Hydrogen writer control. Extend `rust/pg-spawnd/src/launch_tests.rs` and reuse its existing launch fixture.
- X7. E3, changed. cargo target agy_review_spawn::quota_retry_between_agy_models_keeps_stamped_cli_provenance. Asserts B5's Helium first-attempt identity, preserved CLI provenance and admitted fallthrough. Cover an ordinary and a guarded host-fallthrough case in the integration fixture.
- X8. E4, changed. cargo target agy_quota::catalog::native_review_prefers_helium_then_muse_then_subq. Asserts B4's exact native catalog prefix and the required-order control.
- X9. E4, changed. cargo target pg-spawnd::review_order_catalog::tests::published_review_order_matches_catalog. Asserts B4's Helium-first catalog and byte-for-byte regeneration of the packaged projection.
- X10. E5, changed. cargo target pg-spawnd::seat_admission::tests::queued_review_uses_weak_pair_when_a_selector_becomes_unavailable. Asserts B6's limited-seat result, weak-pair eligibility and no new reservation after saturating the initial leg. Drive the real selectors through deterministic reroute ports and exercise each of the three diagnostics. Inject the two new guard diagnostics into the base seam to demonstrate its current hard-error behavior. Keep an unrelated Parameter control and a late-response timeout control.
- X11. E4, changed. cargo target review_catalog_bridge::native_helium_order_preserves_frozen_planner_compatibility. Asserts B4's Helium catalog alias and Hydrogen planner compatibility from the Rust bridge fixture.
- X12. E1, changed. cargo target pg-spawnd::cli_review::route::tests::helium_candidate_scores_survive_attempt_and_shadow_projection. Asserts B1's measured score under the Helium identity in both outputs and a Hydrogen writer snapshot.

Run the new assertions on the landed T8 base before changing the behavior. Verify that the ordinary route and generated catalog still prefer Hydrogen and that the positive guard and queued fallback assertions expose the missing behavior. Keep the existing missing-leg, unrelated-error, required-order and deadline controls.

## Non-goals

Keep Python frozen and retain existing transports, required votes, capacity limits and worker replay. Keep historical model references and implementation Hydrogen entries.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Eligible ordinary preview selects Helium, Muse max, SubQ, then Sonnet. High or critical risk and unrelated tags alone keep the preference with admitted coverage. Both route-evidence projections retain the Helium score and the writer snapshot remains Hydrogen. | X1 X12 |
| B2 | E1 | The planner's protected precedence, including the OpenAI-without-Anthropic branch, survives writer normalization, explicit pins, diff validation, Muse insertion and health demotion. | X2 X3 X4 |
| B3 | E2 | Each CLI selector retains its eligible order or returns the specific Parameter diagnostic for the precedence or availability refusal. | X5 |
| B4 | E4 | The shipped projection regenerates from the registry with Helium first for ordinary native reviews, required ranks intact and the frozen planner compatible. | X8 X9 X11 |
| B5 | E3 | Native review launch uses the Helium model and original AGY quota identity, records the real serving seat and obeys protected ordering on fallthrough. | X6 X7 |
| B6 | E5 | The supervisor can reach weak-pair fallback for each queued selector-availability refusal. Unrelated errors and late responses keep their existing results. | X10 |

Pass the card's smoke and implementation checks for B1–B6. The held-out routing-policy suite checks compatibility with the existing planner, including quota fallback, required seats and the large-context boundary. X1–X12 supply evidence for the Helium change. Update `docs/routing.md`, `docs/spawner-leg-state.md` and `docs/native-codex-writer.md` with the same order, guard and fallback behavior.
