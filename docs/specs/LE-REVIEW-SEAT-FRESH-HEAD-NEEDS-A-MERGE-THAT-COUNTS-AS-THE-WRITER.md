# LE-REVIEW-SEAT-FRESH-HEAD-NEEDS-A-MERGE-THAT-COUNTS-AS-THE-WRITER

- plan_source. Supplied sb12-1102 digest for plangraph:LE-REVIEW-SEAT-FRESH-HEAD-NEEDS-A-MERGE-THAT-COUNTS-AS-THE-WRITER, 2026-12-21 12:33 UTC. SHA-256 of the embedded contract sections 27eb251a83471a8ed866c086216785eceb829ab60240ba61c98b80d5628368c3.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 0058b7e1b11db6ba9ef0c46735bcdf84a37dfdfc3eb8e5ab746425c03e27537d
- tree SHA-256. a39f8a3849fd54d22c848ebabcd6a53057ab2f2db01455c735ac3b194ae47470
- evidence_after_deploy. No deployment required by the item.

## Objective

Attribute a verified mechanical upstream merge to the code writers while retaining freshness checks.

## Decision sources

Use a pinned head with exactly two parents, a second parent matching the freshness witness for upstream, and a clean automatic merge tree identical to the actual tree. A clean merge proof of ancestry alone is insufficient. Unverifiable merges retain head-writer attribution. Exclude families from relevant first-parent writer-side commits plus other existing independent evidence.

## State and ownership

The prepared request owns the resolved head, upstream witness, merge classification and writer exclusion set. Keep them tied to the same Git objects through dispatch and retries. If main moves past the witness, existing freshness admission is authoritative.

Rebase onto the settled item-key launch scope before dispatching this item. This bridge is independent of the automatic review fallback rules.

## Call paths

- E1. Put one public merge-attribution resolver in `rust/worker-core/src/review_merge_writers.rs`. The Rust local and registered readers in `rust/pg-spawnd/src/prompt_git.rs`, prepared admission via `rust/pg-spawnd/src/launch_writers.rs` and CLI range attribution at `rust/plangraph-cli/src/review_git.rs` use that resolver. Replace the Python Git-reading body of `src/plangraph/planner/seats.py::head_writer_families` with deletions and one line invoking `pg-spawnd review-head-writers` through `rust/pg-spawnd/src/cli.rs::execute`. The verb preserves the absent-ref and registered-transport return shapes and validates local refs itself. Resolve the head and independently verify the receiver's trusted upstream tip using the existing freshness source. Never accept a caller-supplied upstream witness by itself. Only if the pinned parent pair and generated tree match, use verified writer-side attribution and omit the mechanical merge trailer. The ordinary route, direct service spawn and launch-spec adapter now call the same resolver on the same candidate and reuse the verified exclusion set. Preserve the raw review ref and old freshness check, and refuse a witness or head move during prepare. The dry-run, launch and retry paths report the same exclusion set for the same pins.

## Reuse

Call public `rust/worker-core/src/writer_families.rs::commit_families` for writer-side attribution and reuse the bounded merge-tree approach from `rust/worker-core/src/git.rs::merges_cleanly`. Existing attributed run evidence continues to join the result. This supersedes head-only trailer reading for proven mechanical merges and complements the fix-floor spec.

## Tests

- X1. E1, changed. cargo target review_merge_writers::review_admission_preserves_code_writer_across_clean_upstream_merge. Asserts B1's observable outcome. File `rust/pg-spawnd/tests/review_merge_writers.rs` (new). Build actual two-parent merges with and without manual edits, vary the merge Writer and exercise local CLI, direct Python service and registered Rust spawn via their normal routes. Assert the Claude seat is admitted on a mechanically merged GPT head, the GPT reviewer remains excluded, a hand edit retains its Writer exclusion, and stale or unverifiable upstream cannot gain the mechanical exception. Confirm the adapter and run record carry the same verified exclusions.

## Non-goals

The stale-base exception proposed for the Keeper-host incident is a separate policy question. Preserve manual merge attribution and same-family exclusions.

The sole Python addition in the implementation scope is the one-line bridge to Rust. Retain the ordinary trailer and stale-base behavior for all paths outside the proved case.

## Open questions

- Q1. What should the ordinary admission record show when merge proof cannot be obtained within its budget? A. Keep ordinary Writer attribution and annotate the failed proof. B. Refuse the merge-shaped request until proof is available. Default A, with the existing stale-base refusal preserved in all cases.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A Claude review seat can review a GPT head after a mechanical upstream merge with an arbitrary merge Writer trailer. A hand-edited merge retains its own writer and an unmerged stale head still refuses. | X1 |

Run the card's exact named checks and require each target to report one passing test per invocation. Record the run output in close evidence. Update the mapped documentation and item changelog fragment, and record the covered capability when the card includes its registry.

For each new source pattern, `docs-map.d/<fragment>.map` denotes the canonical path computed by `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. Expand this placeholder to real paths on the implementation card before dispatch. Map `rust/worker-core/src/review_merge_writers.rs`, `rust/pg-spawnd/tests/review_merge_writers.rs` to `docs/SPAWNER.md` through this card's spawner-area fragment.

Use the scoped documentation fragments listed in the card. For any other mapped page already near or over its budget, replace the relevant prose in place within its verified budget. Keep shared documentation edits out of parallel implementation branches.
