# Build a speculative train with an exact predecessor proof

plan_source: Supplied item `plangraph:TRAIN-SPECULATIVE-NEXT`, sb4 order, 2026-12-21 10:33 UTC.
base commit: 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
card SHA-256: deb752133fe08e1db54048cc366c125536d96b3f482e2736d7df53b8d47f497b
tree SHA-256: 13b718f637c8acd8637418b05879025a2dd875de1c8b4647d92ee280f4d4e412
evidence_after_deploy: With explicit landing authority, record two consecutive trains with overlapping full CI intervals, both final tree proofs and green main.

## Objective

Allow a speculative next train to use its own CI only when tested fast-forward can prove the exact predecessor and the tested candidate tree.

## Decision sources

The supplied owner order 7 and D-7187 remove the listed historical research and rollout prerequisites. `AGENTS.md` and `docs/landing-train.md:4` govern today's landing authority. `rust/plangraph-cli/src/land/cli.rs::require_base_is_tip` is the normal live-main requirement. A speculative request pins the predecessor PR identity, its original main base, its full tested head and tree, and the next candidate's exact head/tree. Read actual predecessor merge identity and parent ordering from forge and Git and verify at promotion. Use the full CI run and attempt for the candidate. A green result on an unrelated head or tree supplies no proof.

## State and ownership

Build-owned provenance stays with the manifest and journaled candidate. Reopening an interrupted build resumes only when stored inputs agree. While the pinned predecessor is open, retain the tested candidate and return a pending refusal without a push. After a verified predecessor merge, accept only if the remote main tip equals the recorded merge commit with ordered parents matching the pinned original base and predecessor head, and the tip tree equals the predecessor tree. Reparent the speculative result on that tip if needed so the promoted commit descends from main and its tree is unchanged. Recheck the validated tree against the full CI attempt, the authorized head binding against applicable GO policy, and use an expected-old ref update. Movement or differing trees invalidate the proof and produce a fresh candidate with fresh CI. A retry after an uncertain publication first reads back the exact promoted commit and tree.

## Call paths

Extend `land-train build --on NAME` with local named predecessor lookup in `rust/plangraph-cli/src/land/cli.rs` and leave the usual base-is-tip branch for ordinary builds. Store and validate predecessor provenance through the same artifact chain. Promotion belongs at the tested-ff boundary described by `tools/merge_batch_land.py::push_tested`; the default scope assumes a Rust caller is active before enabling this mode. `rust/plangraph-cli/src/land/go_land.rs::run_request` binds live PR and merge state. Keep the ordinary behind-main refusal in `rust/pg-spawnd/src/land_go.rs::refusal` for its current caller. Ordinary train-PR merge and queue paths cannot consume speculative CI proof.

## Reuse

Use `rust/plangraph-cli/src/land/ci_full.rs` for CI tree evidence, existing open/freeze/result artifacts, the ref transaction semantics of `tools/merge_batch_land.py::push_tested`, and `rust/pg-train-model/tests/dynamics_speculative.rs` for event ordering. Reuse current GO, protected-path and checked publication controls.

## Tests

- `speculative_next_refuses_while_predecessor_is_open` builds before the predecessor lands and tries the promotion command.
- `speculative_next_promotes_on_exact_merge_and_equal_trees` uses a Git merge fixture whose predecessor head is the second parent, and checks promoted parent and tree.
- `speculative_next_discards_on_main_move_or_tree_mismatch` covers a newer same-tree tip, differing merge tree and a predecessor head replacement.
- `speculative_next_rejects_wrong_ci_attempt_and_non_tested_ff_mode` invokes all promotion paths and simulates main moving after validation. Assert no ref moved.

| Test file | File change | Test IDs and status |
| --- | --- | --- |
| `rust/plangraph-cli/src/land/speculative_tests.rs` | new | new `speculative_next_refuses_while_predecessor_is_open`, `speculative_next_promotes_on_exact_merge_and_equal_trees`, `speculative_next_discards_on_main_move_or_tree_mismatch`, `speculative_next_rejects_wrong_ci_attempt_and_non_tested_ff_mode` |

## Non-goals

This spec grants no authority to reactivate a retired path, change protected main, add a workflow or edit Python policy.

## Acceptance

Run the card command on a fixture remote. For an authorized live trial, capture predecessor PR/head and realized merge commit, candidate head/tree, CI run/attempt intervals and the promoted tip/tree.

Before dispatch, derive each docs-map filename from the exact source path in its tree row and resolve the placeholder in the executable card and matching tree (`CONTRIBUTING.md:517`). The public specs retain the descriptive placeholders. A placeholder is a planning reference and grants no write access.

## Open questions

- Where may the trial run under the current protected merge queue? The options are fixture-only legacy validation, or an owner-authorized tested-ff trial with an approved native caller. The proposed default is fixture-only and hold live activation.
- Which GO binding covers the reparented commit? The options are explicitly authorize both the tested head and derived promoted commit under tree equivalence, or require fresh GO and CI for the reparented commit. The proposed default is hold promotion until routing approves the first contract. If the second is required, re-scope the item because it cannot reuse the speculative CI.
