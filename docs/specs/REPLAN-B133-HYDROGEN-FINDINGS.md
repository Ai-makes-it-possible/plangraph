# REPLAN-B133-HYDROGEN-FINDINGS

- plan_source: Supplied Keeper digest for `plangraph:REPLAN-B133-HYDROGEN-FINDINGS`; retained batch133 7c5a055b, b172 disposition D-6860, dependency D-7088, D-7207 and D-7267.
- base commit: `e75569ca387213a86155c6c1a8727b4f225d4b9a`
- card SHA-256: 0b8d93241fac51955dbed7190f25842925877111e3005ff58a23355f10391b48
- tree SHA-256: f9d567fde6ccef625466244fcdc62d2c2e571e76bffd843a985d1f6c73f35794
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

The spawner remains owner of the finished run record; the Keeper owns authenticated record custody and item/seat accounting. Reuse the existing secure local/mirrored record lookup and file trust checks. The Rust policy sees already-read records and caller expectations and returns a typed proof or refusal. Build the expected heads and item binding from existing Keeper arguments. A missing completion, absent head, scalar or null is a refusal before any membership/equivalence decision. Treat origin receipts and writer records as non-review inputs, reject ambiguous local/mirrored records, and apply the existing exact scope and protected seat requirements. This read-only policy adds no lock, lease, record mutation or scope grant.

## Call paths

`store_waiver.py::_merged_backfill`, the journal verification in `store_merge_locks.py`, and `counted_at_head` and `smart_verdict_leg` all consume the same adapter. Leave capture of trusted records with the adapter. Replace the Python validation/seat-projection block with one Rust call line under D-7250, removing the replaced logic and helpers only when they have no remaining caller. Round-trip the existing seat model, run ID, exact head, optional smart leg and refusal fields. Malformed native output or tool failure maps to the current evidence-unverified behavior. For historical recorded-harness cases accept only the caller's authorized evidence mode with all original passing checks, including file-read and executed-test proof where already required. Preserve family, plan-pin, verdict and scope exclusions. Reuse Rust verdict readers for existing grammars and preserve compatibility with historical accepted texts.

## Reuse

Use `evidence_spawner.py::record` for the trusted read boundary, `review_binding` and the existing completed attempt facts for exact binding, the Rust review evidence model in `worker-core/src/review_part_acceptance.rs` for matching where equivalent, and `land_train_merge_body` for real Keeper record fixtures. No alternate GO, trailer, lane-merge proof or D-id interpretation is needed.

## Tests

- `keeper_review_seat_missing_completion_head_is_an_evidence_refusal` drives the actual Keeper close path from a Rust harness against empty, null, numeric, or mismatched completion head. Include an allowed CLI-reported record with a nonempty list as the completion object to reproduce the remaining base crash. Assert a typed refusal and absence of seat credit or mutation, then complete the same setup with a valid success.
- `keeper_review_seat_secondary_item_requires_exact_binding` uses the real close fixture including normal and special seat scope, two bound items, an unbound third, a foreign head, and conflicting attempts. Confirm the accepted coverage is exactly the intended part and key.
- `keeper_review_seat_legacy_resolution_regressions` drives the frozen Keeper path for PR-less proof with and without a valid lane decision and the zero-padded D-id pair. Run the named pg-policy and merge-body tests in the card for the other resolved findings.

## Non-goals

`COMMIT-MSG-HOOK-GIT-PARITY` owns hook work. Review authorization and legacy GO parsing retain their current owning paths.

## Acceptance

Execute all three Rust commands, identify the cases that were already fixed on main, and attach an other-family delta review for the residual port. Coordinate the shared `keeper_policy.rs` registry and `docs/keeper-operations.md` edits with `TRAIN-DEPLOYMENT-EVIDENCE-GO-ENFORCEMENT` before assigning either writer.
