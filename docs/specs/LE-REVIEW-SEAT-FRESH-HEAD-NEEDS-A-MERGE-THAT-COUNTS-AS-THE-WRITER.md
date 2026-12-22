# LE-REVIEW-SEAT-FRESH-HEAD-NEEDS-A-MERGE-THAT-COUNTS-AS-THE-WRITER

- plan_source. Supplied sb12-1102 digest for plangraph:LE-REVIEW-SEAT-FRESH-HEAD-NEEDS-A-MERGE-THAT-COUNTS-AS-THE-WRITER, 2026-12-21 12:33 UTC. SHA-256 of the embedded contract sections 46c489e870043757b3087167aa98c0d70d791ff52f0c10d3293b37a976cd97b4.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. b8544e32ca35ac1562e96a061451babbc8047afab8f4bc3e402634e170fdba19
- tree SHA-256. b8766d54bef352876319f31cc9e68670d29b119fadc015922e4b230e169eab3b
- evidence_after_deploy. No deployment required by the item.

## Objective

Attribute a verified mechanical upstream merge to the code writers while retaining freshness checks.

## Decision sources

Use a pinned head with exactly two parents, a second parent matching the freshness witness for upstream, and a clean automatic merge tree identical to the actual tree. A clean merge proof of ancestry alone is insufficient. Unverifiable merges retain head-writer attribution. Exclude families from relevant first-parent writer-side commits plus other existing independent evidence.

## State and ownership

The prepared request owns the resolved head, upstream witness, merge classification and writer exclusion set. Keep them tied to the same Git objects through dispatch and retries. If main moves past the witness, existing freshness admission is authoritative.

Rebase onto the settled item-key launch scope before dispatching this item. Install the matching plangraph executable on legacy review hosts before cutting over the existing trailer reader.

## Call paths

- E1. Put one public merge-attribution resolver in `rust/worker-core/src/review_merge_writers.rs`. The Rust local and registered readers in `rust/pg-spawnd/src/prompt_git.rs`, prepared admission via `rust/pg-spawnd/src/launch_writers.rs` and CLI range attribution at `rust/plangraph-cli/src/review_git.rs` use that resolver. Within the existing nested git transport in `src/plangraph/planner/seats.py::head_writer_families`, replace only the subprocess return with `return subprocess.run(["plangraph", "review-head-writers", ref["repo"], *args], capture_output=True, text=True, encoding="utf-8", timeout=30)`. Retain the local subprocess import, existing try/except and returncode checks. Register the bridge at `rust/plangraph-cli/src/port_commands.rs`. It accepts only the two exact request shapes already issued by this Python function, the commit-resolution probe and trailer read at the resolved OID. It validates the repository and operand in Rust and never forwards arbitrary Git arguments. It returns one canonical OID for the first query and one valid model name per line for the second. Keep the two requests bound to the same OID; only the second performs attribution and applies the verified upstream witness. A bounded typed refusal returns nonzero with no result on stdout. The existing Python code already turns those nonzero exits into `src/plangraph/routing_errors.py::SpawnRefused` at `src/plangraph/planner/seats.py:190` and `src/plangraph/planner/seats.py:194`. Missing or timed-out execution retains the existing caught-exception path. The unchanged output parser handles the model lines and keeps the existing family-name validation. The one-line port grammar disallows explicit stdin, errors and check=False keywords at this call site. The plangraph verb must never read stdin, even if the caller passes an open pipe. Its Git children use the null stdin set by `rust/worker-core/src/workspace_resolver.rs::git_command`. Decode bounded Git diagnostic bytes lossily in Rust before writing UTF-8 for the Python caller. Invalid bytes in model attribution must still fail its validation. Omitted check leaves subprocess.run's existing false default, so nonzero status goes through the existing Python returncode checks. The absent-ref and registered-ref returns remain outside the bridge. Resolve the head and independently verify the receiver's trusted upstream tip using the existing freshness source. Never accept a caller-supplied upstream witness by itself. Only if the pinned parent pair and generated tree match, use verified writer-side attribution and omit the mechanical merge trailer. The ordinary route, direct service spawn and launch-spec adapter now call the same resolver on the same candidate and reuse the verified exclusion set. Preserve the raw review ref and old freshness check, and refuse a witness or head move during prepare. The dry-run, launch and retry paths report the same exclusion set for the same pins.

## Reuse

Call public `rust/worker-core/src/writer_families.rs::commit_families` for writer-side attribution and reuse the bounded merge-tree approach from `rust/worker-core/src/git.rs::merges_cleanly`. Existing attributed run evidence continues to join the result. This supersedes head-only trailer reading for proven mechanical merges and complements the fix-floor spec.

## Tests

- X1. E1, changed. cargo target review_merge_writers::review_admission_preserves_code_writer_across_clean_upstream_merge. Asserts B1's observable outcome. File `rust/pg-spawnd/tests/review_merge_writers.rs` (new). Build actual two-parent merges with and without manual edits, vary the merge Writer and exercise local CLI, direct Python service and registered Rust spawn via their normal routes. Assert the Claude seat is admitted on a mechanically merged GPT head, the GPT reviewer remains excluded, a hand edit retains its Writer exclusion, and stale or unverifiable upstream cannot gain the mechanical exception. Confirm the adapter and run record carry the same verified exclusions. Using the compiled plangraph executable on the fixture search path, pass an unreadable head, an unknown Writer, and an unavailable executable through direct Python service admission. Each case raises SpawnRefused and records refused with exit 2 without starting a child. Preserve diagnostic detail in the Rust CLI and the legacy bounded refusal classification in Python. Distinguish genuine empty-ref and registered-ref returns from nonzero refusals. Cover a malformed command shape to prove the bridge cannot run arbitrary Git arguments.

- X2. E1, changed. cargo target review_head_writer_python::legacy_head_writer_suites_use_checkout_cli. Asserts B1's observable outcome. File `rust/plangraph-cli/tests/review_head_writer_python.rs` (new). Run retained pytest files `tests/test_spawner_host_bench.py`, `tests/test_spawner_launch_spec.py`, `tests/test_harness_own_first_route.py`, `tests/test_spawner_review_tools_inline.py` and `tests/test_spawner_review_tools_inline_launch_boundary.py`. Keep direct single-commit refusals, head-card trailer routing, recorded writer families, launch-header exclusions, the trailer-only launch and unreadable-head refusal cases. Launch pytest through `rust/test_support/python.rs::command` with checkout src and tools on PYTHONPATH. Use the checkout-owning artifact resolver specified by `docs/specs/LE-REVIEW-CARD-NO-ITEM-KEY-VERDICT-SKIPPED.md`. Land that test helper before dispatching this item. The isolated test helper can land ahead of the Keeper alert ingress. Supply the plangraph package's exact Cargo or verified nextest artifact and use the helper's isolated build for an uplifted shared target. Stage the selected executable first on a private PATH and assert the resolved file is that exact artifact. X3 and X4 use the same verified artifact. Require successful, nonempty pytest results. Annotate the X2 Rust test with `#[ignore]`. Run it as a required check via the card's `--ignored --exact` invocation after installing `requirements-ci.txt` in the checkout virtual environment. The card first lists the exact ignored test and fails if it is absent. The subsequent run must report one passing test. Missing pytest fails that explicit check. X3 and X4 remain runnable without pytest. The standard Python CI path continues to stage exact-tree artifacts through `.github/actions/fleet-helper/action.yml:97`.

- X3. E1, changed. cargo target review_head_writer_python::head_writer_verb_closes_git_stdin_and_preserves_status. Asserts B1's observable outcome. File `rust/plangraph-cli/tests/review_head_writer_python.rs` (new). Start the real bridge with a held-open caller input pipe. Verify it finishes without waiting for input and that its Git subprocess receives EOF. Use a bounded fixture producer of invalid UTF-8 diagnostic bytes and a nonzero status. Verify valid UTF-8 at the Rust command boundary and SpawnRefused in the unchanged Python caller, with no successful attribution.

- X4. E1, changed. cargo target review_head_writer_python::inline_mimo_limit_with_checkout_head_writer_bridge. Asserts B1's observable outcome. File `rust/plangraph-cli/tests/review_head_writer_python.rs` (new). Port the one parameterized launch-spec case at `tests/test_spawner_launch_spec.py:76`, whose in-test bare PATH at `tests/test_spawner_launch_spec.py:82` would discard the outer pytest prefix while using a local diff_ref. Preserve both context and cap cases, the exact prompt budget boundary and empty-diff check, and the denied-tools and output-cap assertions through the real launch path. Prepare the isolated PATH with the verified plangraph binary and the fixture harness together. Delete only that Python case and its decorators after this Rust case passes. Retain all other launch-spec fixture code, including the head-card cases and the tests whose restricted PATH does not enter the head-writer bridge.

## Non-goals

The stale-base exception proposed for the Keeper-host incident is a separate policy question. Preserve manual merge attribution and same-family exclusions.

The sole Python addition is the literal Rust subprocess delegation. The only other Python edit is deleting the migrated MiMo test and its decorators after the Rust replacement passes. Declare Python-Edit: port review-head-writers on the implementing commit. The D-7207 gate counts Python additions across that commit and validates the executable and verb against `rust/pg-policy/src/line_policy/port_invocation.rs`. Keep the exact card write set and reject extras through path confinement. Continue to use the narrow existing transport and returncode conversion instead of adding Python branching or imports. Retain the ordinary trailer and stale-base behavior for all paths outside the proved case.

## Open questions

- Q1. What should the ordinary admission record show when merge proof cannot be obtained within its budget? A. Keep ordinary Writer attribution and annotate the failed proof. B. Refuse the merge-shaped request until proof is available. Default A, with the existing stale-base refusal preserved in all cases.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A Claude review seat can review a GPT head after a mechanical upstream merge with an arbitrary merge Writer trailer. A hand-edited merge retains its own writer and an unmerged stale head still refuses. | X1 X2 X3 X4 |

Run the card's exact named checks and require each target to report one passing test per test invocation. Document the local checked pytest invocation and PATH setup in `docs/TESTING.md`. Run the committed-range language gate before landing. Record the run output in close evidence. Update the mapped documentation and item changelog fragment, and record the covered capability when the card includes its registry.

For each new source pattern, `docs-map.d/<fragment>.map` denotes the canonical path computed by `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. Expand this placeholder to real paths on the implementation card before dispatch. Map `rust/worker-core/src/review_merge_writers.rs`, `rust/pg-spawnd/tests/review_merge_writers.rs` and `rust/plangraph-cli/tests/review_head_writer_python.rs` to `docs/SPAWNER.md` through this card's spawner-area fragment.

Use the scoped documentation fragments listed in the card. For any other mapped page already near or over its budget, replace the relevant prose in place within its verified budget. Keep shared documentation edits out of parallel implementation branches.
