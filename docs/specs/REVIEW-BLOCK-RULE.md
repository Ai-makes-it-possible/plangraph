# REVIEW-BLOCK-RULE

- plan_source. Operator item Only evidenced findings block; no-verdict replaced by next seat; seat prompt source roles SHA-256 de629e10a691ccbedbaa4d4bc1d5cd655967832ad25661faabfb65edba383d1c
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. b51a670b588a2b25912c1748c7873aee9d2b97c377087cf35d1c90424f66df37
- tree SHA-256. ce25f473e9bd743c4c864884ffd2af40cbaa0bd3c85dc96786f2ff44a895b282
- evidence_after_deploy. No deployment is specified. Retain exact-head receipts showing the promoted blocker, advisory and no-verdict paths during implementation review.

## Objective

Count only evidenced findings as blockers and advance to the next eligible seat when a canonical verdict is missing.

## Decision sources

- The source title in the sb2 handoff of 2026-12-21 at 10.33 UTC is “Only evidenced findings block; no-verdict replaced by next seat; seat prompt source roles”. The header digest covers the UTF-8 title with its trailing newline. The supplied Why, How and Done govern the scope.
- Follow D-5174 and visible Done clauses. The named `docs/plan/improve/areas/a4-efficiency.md`, `docs/plan/improve/PLAN.md` and `items.yaml` section are absent at the pinned base. A blocker needs a reproducer failing on the reviewed head, a pinned done clause and located mismatch or named failing receipt, or corroboration of the same file and line by two distinct reviewer families on a high-risk lane.
- Read risk, required clauses, seat family, reviewed head and check outcomes from authoritative structured inputs. Use exact file and line validation, and accept only receipts bound to the candidate head. Unchecked claims are labeled UNVERIFIED and advisory, even when confidently stated. A bare clause citation is advisory. Pre-existing findings remain advisory under REVIEW-MD-FINDINGS.
- Explicitly label seat prompt source roles in the body. Distinguish operator/runtime instructions, the writer's claim, pinned acceptance criteria, diff/context and reviewer evidence. Data sections cannot set authority or invent a verified receipt.

## State and ownership

- Record evidence classification once for a run and head. Advisory rows flow to merge notes and the miss ledger. A run without a canonical VERDICT becomes no verdict, carries no blocking or approving weight and advances under the existing replacement policy.
- Persist normalized finding signatures by review lineage and head transition. The second occurrence of the same unresolved signature stops the fix loop and produces a structured handoff. Re-ingesting an existing run is idempotent and does not advance the streak.

## Call paths

- E1. Feed the same Rust evidence decision to `rust/pg-spawnd/src/native_review_verdict.rs::review_record_answer`, grouped `review_part_families` joins, the join implementation in `rust/worker-core/src/review_part_acceptance.rs::evaluate_review_join` and `rust/plangraph-cli/src/review_dispatch.rs::evaluate_seats`. The fix loop in `rust/pg-spawnd/src/native_writer_flow.rs` consumes the decision before creating a fix round.
- E2. Emit the source-role labels through `rust/plangraph-cli/src/review.rs::build_base_prompt` and `rust/pg-spawnd/src/native_writer_review.rs::review_prompt`. Keep the labels on split and inline prompts through `rust/pg-spawnd/src/review_part_scope.rs` and `rust/worker-core/src/review_split.rs::format_review_prompt` and its `REVIEW_OUTPUT_SECTION`. Update `src/plangraph/review/tail.md` for compatibility with the frozen Python reader at `src/plangraph/review/prompt.py:125`.
- Sequence the shared schema and tail with REVIEW-MD-FINDINGS. Coordinate native verdict and flow changes with the exact-head stamp item. Reuse REVIEW-AUTO-SPAWN's replacement behavior where available.

## Reuse

- Use `rust/worker-core/src/review_split.rs::unquoted_lines`, native head and entry-point guards, `rust/pg-spawnd/src/review_part_attempt.rs::next_leg`, and `rust/plangraph-cli/src/review_no_verdict.rs::book`. Extend the existing receipt and loop instead of maintaining competing verdict paths.

## Tests

- X1. E1, changed. cargo target review_block_rule::evidence_paths_block_and_unchecked_claims_stay_advisory. Asserts B1's each allowed evidence branch independently blocks and a wrong-head receipt, bare clause, unchecked claim and same-family pair do not. Test file `rust/pg-spawnd/tests/review_block_rule.rs` (new).
- X2. E1, changed. cargo target review_block_rule::missing_verdict_advances_without_changing_coverage. Asserts B2's next eligible seat selection after a reply without a canonical verdict, with the same pinned review inputs. Test file `rust/pg-spawnd/tests/review_block_rule.rs` (new).
- X3. E1, changed. cargo target review_block_rule::repeated_signature_halts_fix_loop_once. Asserts B3's a repeated normalized signature stops the loop while duplicate delivery of one run does not. Test file `rust/pg-spawnd/tests/review_block_rule.rs` (new).
- X4. E2, changed. cargo target review_block_rule::actual_rust_review_prompts_preserve_source_roles. Asserts B4's whole and split native prompt bytes carry the labels and writer or diff data cannot promote itself to operator instructions. Test file `rust/pg-spawnd/tests/review_block_rule.rs` (new).
- X5. E2, changed. cargo target review_block_prompt::cli_review_emits_same_source_roles. Asserts B4's real CLI prompt carries the same labels. Test file `rust/plangraph-cli/tests/review_block_prompt.rs` (new).

## Non-goals

- Do not turn an advisory outcome or missing reply into an acceptance. Keep reviewer independence and risk thresholds.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The fixture verifies each allowed evidence branch independently blocks and a wrong-head receipt, bare clause, unchecked claim and same-family pair do not. | X1 |
| B2 | E1 | The fixture verifies next eligible seat selection after a reply without a canonical verdict, with the same pinned review inputs. | X2 |
| B3 | E1 | A repeated normalized signature stops the loop. Duplicate delivery of one run leaves the count unchanged. | X3 |
| B4 | E2 | Actual Rust prompts preserve source authority across CLI, whole native and split native reviews. | X4 X5 |

`cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test review_block_rule && cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test review_block_prompt`

Update `docs/REVIEW-METHOD.md`, `docs/SPAWNER.md`, `docs/native-codex-writer.md` for the affected entry points and committed documentation map.

Before dispatch, expand `docs-map.d/<fragment>.map` in the implementation card and tree to one exact source-keyed row per new Rust file without a matching committed rule. Derive each path with the public `rust/worker-core/src/writer_docs_map.rs::fragment_path` export and map the source to its write-set guide.

## Open questions

- How should a repeat span fixes? Options are exact head only or the same normalized class/location/trigger signature across successive heads in one fix lineage. Default to the latter with idempotency by seat run ID. Confirm the omitted text after 'review/tail.' and the required merge-note and miss-ledger storage if the named plan files differ from the visible item.
