# REPLAN-B133-HYDROGEN-FINDINGS

- plan_source: Supplied Keeper digest for `plangraph:REPLAN-B133-HYDROGEN-FINDINGS`; retained batch133 7c5a055b, b172 disposition D-6860, dependency D-7088, D-7207 and D-7267.
- base commit: `e75569ca387213a86155c6c1a8727b4f225d4b9a`
- card SHA-256: 4fe188afdc46fac3b13b39b31a2616c8f0ec62958e62adafa90f076bd59f80e5
- tree SHA-256: ba47e339a5c42bab6bf17eae4e715e3eba0f3b7cb2c7cc8acfeceb3c87cdad56
- evidence_after_deploy: Record a dispatched part’s exact reviewer binding and Keeper merge-close result, plus a two-key valid positive control and a headless-witness refusal. Retain the delta review and each original finding's delivery SHA or verification receipt.

## Objective

Finish the retained batch133 merge-close evidence fixes on current main and prove the original Hydrogen findings against the live Rust and Keeper paths.

## Decision sources

| Original finding | Disposition on the pinned base |
| --- | --- |
| Completion without a head crashes review evidence | The base's final membership predicate in `evidence_spawner.py:235` refuses ordinary records with an empty completion. The preceding CLI-reported predicate at line 224 can still call `.get()` on a truthy non-object completion. Move per-record validation into Rust and accept only nonempty exact typed heads before any compare or proof extraction. Cover both malformed shapes as typed evidence refusals at the Keeper door. |
| Singular Class-Search count and trailing prose | Main commit `4aa90c7cf` and `rust/pg-policy/tests/plan_item_trailers.rs::class_search_accepts_hit_and_hits_and_refuses_trailing_prose_with_the_form` cover the range check. Keep that acceptance and refusal. D-7088 keeps commit-hook parity as its downstream item. |
| PR-less lane merge incorrectly flagged as missing GO | `store_waiver.py:734` identifies the legacy lane proof and `store_context.py:790` excludes that proof from PR GO inventory. Preserve the existing check and test a PR-less positive and refused proof in the fixture. |
| Frozen zero-padded decision ID | `context_sources.py:51` and `:851` canonicalize D-IDs for context and frozen evidence. Verify the padded/unpadded lookup equivalence. |
| Seats present but the seat-flags item has no commit | `edb0f743e` and `land_train_merge_body.rs::merge_body_citations_are_counted_for_each_item_and_part_by_the_keeper` provide exact part-head and secondary-key coverage at main. Verify refusal of uncited and wrong-head seats and positive close of a secondary key. Cite the delivery or use the missing item's own Plan-Item trailer only for a demonstrated fix. |

The retained branch at `7c5a055b` and historical spec at `a3e6d88f3` document the original findings and b172 follow-up. D-6860 describes a historical exception in the kept lane. Rule 3.124 and D-7267 changed production admission. Reuse current witnessed/CLI-reported scope where authorized by the calling paths at this base. Do not replay the old train override or the historical Python implementation into main. Keep the reviewed original commits untouched. Use a forward patch on green main for the remaining native change and bind the review to that diff.

## State and ownership

The spawner owns the finished record. Keeper owns custody and accounting, including trusted local/mirrored lookup, ref validation and item/run/host identity checks. The native request has `expected_heads: Vec<CommitSha>` in every case, even for a single head. Normalize the single-head string from `require_train_review` and the list from `_merged_backfill` into the same array at the bridge. Reject null, empty, duplicate, non-string or malformed heads before validation. Pass the expected diff and smart-verdict bindings and caller booleans independently. A scalar, null or missing completion or head refuses before any completion field lookup or membership test.

## Call paths

`store_waiver.py::_merged_backfill`, `store_merge_locks.py::require_train_review`, `counted_at_head` and `smart_verdict_leg` continue through the same adapter. Replace the validation and projection block within the trusted-record loop with one call-and-append line. Success exits 0 and writes exactly one JSON seat object with `model`, `verdict`, `run_id`, `head` and the optional `smart_leg`. A policy refusal exits 1, malformed input or an internal policy error exits 2. Both write empty stdout and bounded stderr with a reason code. The bridge decodes stdout using `json.loads` with subprocess checking omitted. An empty or malformed stdout raises `JSONDecodeError` (a `ValueError`), which `_merged_backfill` and the `require_train_review` callers already translate to the existing evidence refusal. Spawn I/O errors follow their caught `OSError` path. Bound inputs and consume an internal deadline in Rust so timeout returns empty stdout and exit 2. Validate native output shape at the Rust boundary before emission.

`rust/pg-policy/src/line_policy/port_invocation.rs::validate` currently requires a pre-existing input value and accepts `return json.loads(...)`, while this bridge assembles a fixed JSON object and appends the decoded seat. Obtain a Gate-Edit decision for the two exact Keeper port envelopes before dispatch. Under that grant add a capability-specific grammar case for the literal `keeper-policy review-seat` command, the fixed payload keys below, and the single append/decode envelope. The second case is the exact deployment-inventory handoff specified by its dependent card. Keep generic bridge rules intact. Tests in `rust/pg-policy/tests/language_gate.rs` must prove that both allowlisted envelopes pass and a changed argv, subprocess control option, additional Python statement or caller-defined payload code refuses. Record the ports in `rust/pg-policy/python-port-inventory.tsv` when each Python call actually lands.

## Reuse

Use `evidence_spawner.py::record` for custody and `worker-core/src/review_part_acceptance.rs` for existing binding checks where equivalent. The stdin payload carries only `record`, `expected_heads`, `expected_review_binding`, `allow_cli_reported`, `require_diff_head`, `require_explicit_accept`, `train_delta`, `verdict_binding`, `family`, `required_leg_ids`, `smart_leg_ids` and `sonnet_leg_id`. Resolve these former Python helper dependencies as follows.

| Current helper | Retained owner at the boundary |
| --- | --- |
| `review/family.py::model_family` | Pass the trusted `family` projection, using the existing typed served-model check. Rust compares it with the record's asserted served family. |
| `evidence_spawner.py::_passing_review` and `review/verdict.py::has_files_read` | Share `worker-core/src/review_split.rs::parse_verdict_text`, `parse_test_gaming_text` and `has_files_read`. Add the existing Keeper-specific suffix/order profile in that module, preserving accepted legacy wording and rejecting fences, conflicting verdicts, duplicated gaming and trailing prose. |
| `evidence_spawner.py::_quota_refusal` and `_one_serving_attempt` | Reuse provider-shape detection in `worker-core/src/run/review_quota.rs::reason`. Preserve the Keeper's accepted subset and the legacy sole empty-attempt placeholder. Keep eligibility separate from producer telemetry. |
| `evidence_spawner.py::_required_seat` | Pass `planner/legs.py::REVIEW_SEAT_LEGS` as `required_leg_ids`. Rust checks the record's exact chosen leg ID and file-read proof. |
| `evidence_spawner.py::_smart_verdict_leg` | Pass `planner/seats.py::smart_review_legs` as `smart_leg_ids` and `planner/legs.py::REVIEW_SONNET` as `sonnet_leg_id`. Rust preserves the chosen/served attempt match, Sonnet effort requirement, request binding and file-read condition. |

## Tests

- `keeper_review_seat_missing_completion_head_is_an_evidence_refusal` drives the actual Keeper close path from a Rust harness against empty, null, numeric, or mismatched completion head. Include an allowed CLI-reported record with a nonempty list as the completion object to reproduce the remaining base crash. Assert a typed refusal and absence of seat credit or mutation, then complete the same setup with a valid success.
- `keeper_review_seat_secondary_item_requires_exact_binding` uses the real close fixture including normal and special seat scope, two bound items, an unbound third, a foreign head, and conflicting attempts. Confirm the accepted coverage is exactly the intended part and key.
- `keeper_review_seat_legacy_resolution_regressions` drives the frozen Keeper path for PR-less proof with and without a valid lane decision and the zero-padded D-id pair. Run the named pg-policy and merge-body tests in the card for the other resolved findings.
- `keeper_evidence_ports_accept_only_the_named_bridge_envelopes` drives the real `pg-policy --base` port gate with both permitted call shapes and malformed alternatives. In the Keeper integration also exercise a scalar caller head, a part-head list, and both nonzero native exits as caught `ValueError`.

## Non-goals

`COMMIT-MSG-HOOK-GIT-PARITY` owns hook work. Review authorization and legacy GO parsing retain their current owning paths.

## Acceptance

Run the card's Rust commands and identify the regressions already fixed on main. Attach an other-family delta review and the Gate-Edit decision for the bridge allowance. Land this port first. The deployment-inventory card names it as the prerequisite for `keeper_policy.rs`, `docs/keeper-operations.md`, `capabilities.toml` and the shared port declaration work.
