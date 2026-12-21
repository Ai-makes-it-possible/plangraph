# LE-REVIEW-SAME-HEAD-ROUND-EMPTY-DELTA-NO-VERDICT

- plan_source. Supplied sb12-1102 digest for plangraph:LE-REVIEW-SAME-HEAD-ROUND-EMPTY-DELTA-NO-VERDICT, 2026-12-21 12:33 UTC. SHA-256 of the embedded contract sections 31fadb3e87ea40c2d4a39690e716ea0a85c38f7579d6d37052f4dee0037e8266.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 9cdc43c60eb0a56e51a5e0c2f63cbbfc993082f99a2cf1fd3a6ccb5f27cc019f
- tree SHA-256. 87284326adf85be291ecd6ecfb4f44af340230391272e62c548b381aa5d41455
- evidence_after_deploy. Read the queue log or run record for one real same-head round ending in a verdict.

## Objective

Make standalone same-head review rounds re-evaluate refuted findings against the full bound diff.

## Decision sources

The prior review’s stored exact head and current resolved head establish same-head status. The original baseline is the resolved review base, still subject to current freshness policy. `rust/pg-spawnd/src/native_writer_review.rs::review_delta_base` and `review_prompt` already handle this case for the native writer. `rust/plangraph-cli/src/review_git.rs::resolve_range` still refuses a standalone same-head `--previous-head` request.

## State and ownership

Bind prior review identity and answer to the same repository, scope and head. Save the submitted writer refutations as evidence separate from instructions. Do not infer same-head round approval from arbitrary prior text or an empty range. Store the selected full range and referring review with the new run.

Hard dependency: land LE-REVIEW-ROUND-STARTS-NEW-REVIEWER-SESSION first and rebase the CLI edits onto its authoritative prior-run selector and writer-reply input. Branch on a verified equality of prior and current OIDs before constructing a delta. A same-head refutation round uses the original full base-to-head binding, which supersedes the prerequisite's generic previous-head-as-base rule for this case only.

## Call paths

- E1. At `plangraph review --seats`, resolve the checked prior review and an exact current head before choosing the range. For an unchanged-head refutation round, request full base-to-head diff and ask for a keep or drop decision on every earlier HIGH and MED, citing new evidence where a finding stands. For a changed head, retain existing delta eligibility.

## Reuse

Reuse the native writer's same-head range and wording semantics and `rust/plangraph-cli/src/review_dispatch.rs` authoritative record lookup. The continuation spec owns general reviewer-session reuse. This closes the standalone path left open by the earlier same-head native fix.

## Tests

- X1. E1, changed. cargo target review_same_head_round::same_head_refutation_round_dispatches_full_range. Asserts B1's observable outcome. File `rust/plangraph-cli/tests/review_same_head_round.rs` (new). Drive the public command with a pinned previous review and a same-head refutation. Check spawn request, saved prompt and final verdict. Include wrong-head evidence, an actually empty patch and a later changed head as controls.

## Non-goals

Preserve actual empty-diff refusals and native writer behavior already on main.

## Open questions

- Q1. Which approved writer-reply source supplies refutations for the standalone round? A. A bounded writer-answer file tied to the prior run selector from the continuation spec. B. The same binding from an authorized stored writer reply. Default A. The prior run selector remains required in either case.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The saved prompt contains the full nonempty diff reference, previous review and writer refutations and produces a verdict. | X1 |
| I1 | E1 | The operator can inspect the recorded check against the deployed contract. | judged: deployment evidence / Read the queue log or run record for one real same-head round ending in a verdict. / Save the run or observed interval receipt with the item. |

Run the card's exact named checks and require each target to report one passing test per invocation. Record the run output in close evidence. Update the mapped documentation and item changelog fragment, and record the covered capability when the card includes its registry.

For each new source pattern, `docs-map.d/<fragment>.map` denotes the canonical path computed by `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. Expand this placeholder to real paths on the implementation card before dispatch. Map `rust/plangraph-cli/tests/review_same_head_round.rs` to `docs/SPAWNER.md` through this card's spawner-area fragment.

Use the scoped documentation fragments listed in the card. For any other mapped page already near or over its budget, replace the relevant prose in place within its verified budget. Keep shared documentation edits out of parallel implementation branches.
