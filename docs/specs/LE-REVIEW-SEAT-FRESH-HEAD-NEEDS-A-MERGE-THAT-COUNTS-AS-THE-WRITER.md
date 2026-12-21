# LE-REVIEW-SEAT-FRESH-HEAD-NEEDS-A-MERGE-THAT-COUNTS-AS-THE-WRITER

- plan_source. Supplied sb12-1102 digest for plangraph:LE-REVIEW-SEAT-FRESH-HEAD-NEEDS-A-MERGE-THAT-COUNTS-AS-THE-WRITER, 2026-12-21 12:33 UTC. SHA-256 of the embedded contract sections f9279326a2bedbec6893f34206ba38ff7666ce422bf4dbe33a18f12e527a5821.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 61cf3c9ced59af1f07d04f80769b40c52129aa0c227557e2acc266f41b104c5c
- tree SHA-256. 676f89b8fbabef0e3f28c74f6a5fae4e41f140ebfee9752fa4ba4a6bba9b92e1
- evidence_after_deploy. No deployment required by the item.

## Objective

Attribute a verified mechanical upstream merge to the code writers while retaining freshness checks.

## Decision sources

Use a pinned head with exactly two parents, a second parent matching the freshness witness for upstream, and a clean automatic merge tree identical to the actual tree. A clean merge proof of ancestry alone is insufficient. Unverifiable merges retain head-writer attribution. Exclude families from relevant first-parent writer-side commits plus other existing independent evidence.

## State and ownership

The prepared request owns the resolved head, upstream witness, merge classification and writer exclusion set. Keep them tied to the same Git objects through dispatch and retries. If main moves past the witness, existing freshness admission is authoritative.

Rebase onto the settled item-key launch scope before dispatching this item. Install the matching plangraph executable on legacy review hosts before cutting over the existing trailer reader.

## Call paths

- E1. Put one public merge-attribution resolver in `rust/worker-core/src/review_merge_writers.rs`. The Rust local and registered readers in `rust/pg-spawnd/src/prompt_git.rs`, prepared admission via `rust/pg-spawnd/src/launch_writers.rs` and CLI range attribution at `rust/plangraph-cli/src/review_git.rs` use that resolver. Within the existing nested git transport in `src/plangraph/planner/seats.py::head_writer_families`, replace only the subprocess return with `return subprocess.run(["plangraph", "review-head-writers", ref["repo"], *args], capture_output=True, text=True, encoding="utf-8", timeout=30)`. Retain the local subprocess import, existing try/except and returncode checks. Register the bridge at `rust/plangraph-cli/src/port_commands.rs`. It accepts only the two exact request shapes already issued by this Python function, the commit-resolution probe and trailer read at the resolved OID. It validates the repository and operand in Rust and never forwards arbitrary Git arguments. It returns one canonical OID for the first query and one valid model name per line for the second. Keep the two requests bound to the same OID; only the second performs attribution and applies the verified upstream witness. A bounded typed refusal returns nonzero with no result on stdout. The existing Python code already turns those nonzero exits into `src/plangraph/routing_errors.py::SpawnRefused` at `src/plangraph/planner/seats.py:190` and `src/plangraph/planner/seats.py:194`. Missing or timed-out execution retains the existing caught-exception path. The unchanged output parser handles the model lines and keeps the existing family-name validation. The absent-ref and registered-ref returns remain outside the bridge. Resolve the head and independently verify the receiver's trusted upstream tip using the existing freshness source. Never accept a caller-supplied upstream witness by itself. Only if the pinned parent pair and generated tree match, use verified writer-side attribution and omit the mechanical merge trailer. The ordinary route, direct service spawn and launch-spec adapter now call the same resolver on the same candidate and reuse the verified exclusion set. Preserve the raw review ref and old freshness check, and refuse a witness or head move during prepare. The dry-run, launch and retry paths report the same exclusion set for the same pins.

## Reuse

Call public `rust/worker-core/src/writer_families.rs::commit_families` for writer-side attribution and reuse the bounded merge-tree approach from `rust/worker-core/src/git.rs::merges_cleanly`. Existing attributed run evidence continues to join the result. This supersedes head-only trailer reading for proven mechanical merges and complements the fix-floor spec.

## Tests

- X1. E1, changed. cargo target review_merge_writers::review_admission_preserves_code_writer_across_clean_upstream_merge. Asserts B1's observable outcome. File `rust/pg-spawnd/tests/review_merge_writers.rs` (new). Build actual two-parent merges with and without manual edits, vary the merge Writer and exercise local CLI, direct Python service and registered Rust spawn via their normal routes. Assert the Claude seat is admitted on a mechanically merged GPT head, the GPT reviewer remains excluded, a hand edit retains its Writer exclusion, and stale or unverifiable upstream cannot gain the mechanical exception. Confirm the adapter and run record carry the same verified exclusions. Using the compiled plangraph executable on the fixture search path, pass an unreadable head, an unknown Writer, and an unavailable executable through direct Python service admission. Each case raises SpawnRefused and records refused with exit 2 without starting a child. Preserve diagnostic detail in the Rust CLI and the legacy bounded refusal classification in Python. Distinguish genuine empty-ref and registered-ref returns from nonzero refusals. Cover a malformed command shape to prove the bridge cannot run arbitrary Git arguments.

## Non-goals

The stale-base exception proposed for the Keeper-host incident is a separate policy question. Preserve manual merge attribution and same-family exclusions.

The sole Python addition is the literal Rust subprocess delegation. Declare Python-Edit: port review-head-writers on the implementing commit. The D-7207 gate counts Python additions across that commit and validates the executable and verb against `rust/pg-policy/src/line_policy/port_invocation.rs`. Keep the exact card write set and reject extras through path confinement. Continue to use the narrow existing transport and returncode conversion instead of adding Python branching or imports. Retain the ordinary trailer and stale-base behavior for all paths outside the proved case.

## Open questions

- Q1. What should the ordinary admission record show when merge proof cannot be obtained within its budget? A. Keep ordinary Writer attribution and annotate the failed proof. B. Refuse the merge-shaped request until proof is available. Default A, with the existing stale-base refusal preserved in all cases.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A Claude review seat can review a GPT head after a mechanical upstream merge with an arbitrary merge Writer trailer. A hand-edited merge retains its own writer and an unmerged stale head still refuses. | X1 |

Run the card's exact named checks and require each target to report one passing test per test invocation. Build the plangraph command for the test interpreter and run the committed-range language gate before landing. Record the run output in close evidence. Update the mapped documentation and item changelog fragment, and record the covered capability when the card includes its registry.

For each new source pattern, `docs-map.d/<fragment>.map` denotes the canonical path computed by `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. Expand this placeholder to real paths on the implementation card before dispatch. Map `rust/worker-core/src/review_merge_writers.rs`, `rust/pg-spawnd/tests/review_merge_writers.rs` to `docs/SPAWNER.md` through this card's spawner-area fragment.

Use the scoped documentation fragments listed in the card. For any other mapped page already near or over its budget, replace the relevant prose in place within its verified budget. Keep shared documentation edits out of parallel implementation branches.
