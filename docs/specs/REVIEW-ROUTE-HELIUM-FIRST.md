# REVIEW-ROUTE-HELIUM-FIRST

- plan_source. D-7366 option b, with the D-7362 and D-7363 review preference SHA-256 72e920ced3853c6cb7dbdfb7a3df12f1b250f70fb834c5186581c7961448ff9c
- base commit. c8f476826839f2c6e1cbace480d9cfa4bcadbe2b
- card SHA-256. 2e8cbf6142c4bd748f0719eeb504bfbf4a36d0a7863e9d7cab49fddae2775db5
- tree SHA-256. fca7005ed1f82b2381dd3bc1f6e615fe3adb134c3939ea1779fa1582181fd138
- evidence_after_deploy. Record the landed candidate head, ordinary and protected preview receipts, the launch attempt order, and the queued fallback check and CI receipt.

## Objective

D-7758 sets the review order to Muse Ember on OpenCode Go, Muse Ember on Meta,
Gemini Hydrogen high while its quota is available, then direct Claude Sonnet 5.6
at high effort. The remaining admitted legs follow their prior relative order.
On ordinary cards SubQ follows them, ahead of only the Argon legs and the legs
outside the review order. The large-context SubQ path continues to cover
requests beyond the ordinary window.

Seat one family outside all writer families on cards without a credential part,
including high and witness-required reviews (D-7461, D-7758, D-7765).
D-7827 lets Claude vote on GPT's commits and GPT vote on Claude's commits, with one vote per range covering the exact head, a third family for guarded ranges, and planned seat membership whenever a pair is required.
A card with a credential part and a card with `required_review_pair` seat two
independent families using the required chain, and are refused when fewer than
two are admitted. Credential reviews keep the Claude availability lock.
Repository access, serving witnesses, quota, request bounds and harness
availability still govern admission.

## Implementation

- Update the planner's review order. Keep the native GPT seat on its existing
  medium-effort model and apply the existing gateway effort approval policy.
- Keep the direct Sonnet seat ID for existing records and serve Sonnet 5.6 at
  high effort. Both Sonnet model versions require test evidence for a counted
  pass. The split join validates native witnesses from either version.
- Preserve the explicit pair's two-family requirement and verify the GO
  result for healthy routes and missing chain legs. Preserve reader edges
  and their line numbers in split integration scopes.

## Evidence

Exercise the quota fallbacks and writer exclusions for ordinary and
credential cards, plus the required pair with and without the earlier legs.
Verify that a 5.5 or 5.6 pass without a test report is refused and that bound
split witnesses for both versions join. Check the changed source and affected
tests before recording the candidate head.

## Removed Python tests

Each removed test has a Rust successor or asserted a rule that D-7758, D-7461 or
D-7765 replaced. Successors without a path are in
`rust/pg-spawnd/tests/review_route_order.rs`; `seat_groups` is its module.

| Removed test | Successor or replaced rule |
| --- | --- |
| `test_leg_claude_haiku.py::test_review_route_ends_with_haiku_for_mimo_writer` | `review_quota_fallback_uses_sonnet_and_not_haiku` |
| `test_muse_fix_round1.py::test_a_smart_review_is_joined_by_the_muse_seat_never_replaced` | D-7461: one seat; Muse and its Meta substitute: `review_quota_fallback_keeps_muse_meta_gemini_sonnet_order` |
| `test_muse_fix_round1.py::test_d7192_second_seat_is_subq_then_deepseek` | D-7461: no second seat; the pair on request: `a_required_pair_card_gets_two_families` |
| `test_muse_fix_round1.py::test_d7192_a_subq_writer_gets_deepseek_as_second_seat` | D-7461: no second seat; writer fence: `admitted_review_prefix_and_writer_fences` |
| `test_planner_routing.py::test_writer_order_d2683_review_order_unchanged` | D-7758 order: `full_review_routes_keep_their_admission_boundaries` |
| `test_review_gpt_native_codex_leg.py::test_review_order_names_gpt_first_then_mimo_deepseek_and_argon_late` | D-7758 order: `full_review_routes_keep_their_admission_boundaries` |
| `test_review_gpt_native_codex_leg.py::test_claude_written_diff_routes_gpt_first_in_codex` | D-7758: Muse first; GPT stays in Codex at medium: `full_review_routes_keep_their_admission_boundaries` |
| `test_review_gpt_native_codex_leg.py::test_gpt_written_diff_skips_the_gpt_leg` | `full_review_routes_keep_their_admission_boundaries` |
| `test_route_order_d6652.py::test_d7209_claude_is_an_all_role_fallback` | `rust/pg-spawnd/tests/agy_quota.rs::claude_admission_across_roles_and_primary_quota_states` |
| `test_route_order_d6652.py::test_review_needs_two_seats_on_a_standard_head_too` | D-7461: one family; `high_and_quota_limited_reviews_keep_one_independent_seat` |
| `test_route_order_d6652.py::test_a_credential_tagged_diff_gets_the_claude_seat` | D-7758 order; two families: `a_credential_card_gets_an_independent_pair` |
| `test_route_order_d6652.py::test_a_credential_diff_keeps_both_required_seats_and_adds_sonnet` | `a_credential_card_gets_an_independent_pair`, `credential_reviews_keep_the_claude_lock_and_training_fence` |
| `test_route_order_d6652.py::test_f10_routes_one_independent_smart_seat_joined_by_muse_on_ordinary_heads` | D-7461: one seat; `admitted_review_prefix_and_writer_fences` |
| `test_route_order_d6652.py::test_f10_limited_hydrogen_routes_the_complete_weak_pair` | D-7461: no weak pair; `review_quota_fallback_keeps_muse_meta_gemini_sonnet_order` |
| `test_route_policy_review_choice.py::test_f10_native_workspace_uses_the_weak_pair_after_a_bounded_stop` | `seat_groups::native_workspace_bounded_stops_preserve_the_head_or_refuse_dirt` |
| `test_route_policy_review_choice.py::test_f10_group_launch_uses_smart_alternates_then_the_other_required_seat` | `seat_groups::review_group_tries_admitted_alternates_before_replacing_its_seat` |
| `test_route_round3.py::test_review_seats_follow_each_legs_request_limit` | `admitted_review_seat_fits_the_request_and_covers_the_writer` |

The ten Python lines of this change are ported by
`plangraph:REVIEW-ROUTE-VALVE-LINES-IN-RUST`.
