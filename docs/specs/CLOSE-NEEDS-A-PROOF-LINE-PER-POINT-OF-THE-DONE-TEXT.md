# CLOSE-NEEDS-A-PROOF-LINE-PER-POINT-OF-THE-DONE-TEXT

- Dispatch blocked until `plangraph:MERGE-NAMES-THE-PROOF-OF-EVERY-DONE-POINT` lands its shared parser and Keeper close binding.
- plan_source. SHA-256 999ca3f5601a7907d70aacf5c725cbcade35faef816effd9568efda8702c23c9 of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. 632e28e2f2c96eea98e36dbf179bc6317ae12c687bf159b2c4283f464075f9d8
- tree SHA-256. 6e5ed27db40059c157faa7f4e0b1ba1aed92f6263551708ac4265850327ffc69
- evidence_after_deploy. Read the first 30 closes after activating the gate and record zero false closes. Show one merged-but-held item and its eligible dependent.

## Dispatch prerequisites

- Item plangraph:MERGE-NAMES-THE-PROOF-OF-EVERY-DONE-POINT
- Held at dispatch false

## Objective

Keep an item open until the closing gate binds a proof line to every point of its current done text.

Serves. WISH-PIPELINE-RUNS-BY-ITSELF.

Chain. A landing supplies immutable proof lines. Keeper gates the close and returns the unresolved points.

Takes in. Keeper done criteria, landed head and reviewed evidence.

Gives. A close transition or a merged item with named missing proof.

Replaces. Close by merge, manual action or decision alone on a non-decision item.

## Decision sources

Source summary. Pipeline-plan-1307 D-7821, D-7823 and O15. All four paths need a proof per point.

Use the ordered `done_criteria` text and bind each verified line to the item, definition revision, point index and exact point text. In `done.d/<project>/<ID>.toml` the author names the test with the prerequisite’s `path::name` syntax. Resolve the declaration at the immutable main object to report `file:line`. Keeper fills `green_run` in the verified evidence from the project's CI after landing. The committed test proof carries its test reference under the existing point format.

Accept the exact landing SHA on the registered default branch, or the explicitly pinned default-branch SHA for a close with no landing. Read the configured project's CI through the existing commit evidence boundary in `src/plangraph/keeper/evidence.py`. For GitHub Actions, use the latest applicable completed successful workflow run and attempt on that SHA and a passing row for the resolved test's package, target and full test name in its per-test results. Plangraph's `.github/workflows/tests.yml` already uploads `rust-junit-shard-*` from nextest and runs on pushes to main. Reuse the bounded listings, archive download and JUnit parsing in `ci_watch/github.rs` and `ci_watch/timing/junit.rs`. Keep a verified proof fact with repository, tested SHA, workflow, run, attempt and test identity in Keeper's existing landing evidence. A green aggregate, a failed, skipped or ambiguous test, or absent per-test evidence leaves that point unproved. Use the same per-test evidence contract for other configured CI providers. Report unavailable per-test evidence when a provider supplies only check conclusions.

Keep `state = "live"` and require a per-point Keeper evidence receipt with host and observation time strictly after merge, or after the pinned revision was accepted for a close with no landing. A decision-backed point uses `state = "decision"` and the authorized decision ID in `proof`. A decision row alone can satisfy a decision-only item. Deployment evidence can satisfy only a deployment point. The shared reader displays pending run and live evidence before merge.

The Keeper release operator enables the close gate by activating the upgraded Keeper daemon. Its `python/daemon.rs::run_keeper_daemon` installs the gate unconditionally before serving requests, for every project managed by that daemon and for every attempted transition to done. O15 replaces the prerequisite’s `done.d/README.md` activation rule and named-decision exemption for Keeper closes. The pre-merge feedback still uses the prerequisite’s base-commit rule. Existing done rows stay subject to the separate audit.

## State and ownership

Collect immutable proof facts outside the writer lock and compare the criteria and landing under the final write transaction. Missing, unavailable or stale proof keeps merged state visible to dependents and reports `merged, proof missing` with point names. Preview and apply share the same judgment. Reviewers judge the sufficiency of each proof.

## Call paths

- E1. Run one Rust gate on scheduled automatic close, named/manual close, ordinary finish and decision close. Use `python/delivery.rs::delivery_proofs`, `python/scheduled_close.rs::recheck` and `python/frozen_apply.rs::write` for scheduled `Store.close_merged_auto`. Use `daemon/named.rs::run` and `python/delivery/manual.rs::go_proof` for `Store.close_merged`, including the explicit decision argument. In `python/daemon.rs::run_keeper_daemon` install Rust bindings for the Store boundaries. Wrap the finish transition in `src/plangraph/keeper/store_review.py::_pass` and decision writes from `store_close.py::close_on_decision`, `store_decision_close.py::close_decision`, `store_answer.py::_answer` and `store_card_updates.py::_add_decision`. Gather facts before the original write, bind the expectation to the attempt, and enforce it on the final done update under the same transaction. Treat direct Store/API calls without an authenticated proof envelope as missing evidence. Use the existing embedded Store hook and transaction wrappers to fence direct SQL done updates on the answer/decision paths. Return the ordered missing points without retrying as a transaction failure. An aggregate decision/answer write with an unproved close must not write that close. Scope these wrappers to actual done transitions so review returns and ordinary answers retain their behavior. Use existing Rust bindings without Python edits. Report through `refresh_preview/report.rs::attach_dispositions` and `merge_close.rs`.

## Reuse

The prior parser is locally recoverable from before `b2172e7d6`, which withdrew the incomplete proof gate. Extend the parser and proof contract landed by MERGE-NAMES-THE-PROOF-OF-EVERY-DONE-POINT with verified evidence facts. Reuse `decision_row.rs::check_row` and existing CI and live observation sources.

Add exact source mappings using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. The prerequisite owns the mapping for `rust/worker-core/src/done_proofs.rs`.

Register the source mapping `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/done_proof_close.rs` to `docs/keeper/merged-close.md` in its own fragment.

Register the source mapping `rust/plangraph-cli/tests/keeper_close_proofs.rs` to `docs/keeper/merged-close.md` in its own fragment.

## Tests

- X1. E1, changed. cargo target plangraph-cli::keeper_close_proofs::all_close_doors_name_the_unproved_point. Asserts B1's four closure paths retaining a merged item and naming point three of three with two valid lines. Invoke the four production doors on the real embedded daemon and isolated Store, including direct authenticated calls and the answer/decision batch variant. Reuse the fixture in `tests/keeper_merge_refresh/prerequisites/fixture.rs`.
- X2. E1, changed. cargo target plangraph-cli::keeper_close_proofs::proof_rows_bind_to_green_main_and_post_merge_live_evidence. Asserts B1's exact landed revision and post-landing run lookup without a committed run ID. Cover a missing, skipped or ambiguous test, a successful aggregate without the test row, wrong SHA or attempt, old live line, deploy-only proof, changed criteria and the all-valid control. Assert that the upgraded daemon enforces the gate for a peer and for plangraph even when the landing base lacks `done.d/README.md`.

## Non-goals

Propose `AUDIT-PRIORITY-CLOSES-AGAINST-DONE-TEXT` for GPT review in groups of 40 of priority 10 and 9 closes since December 1 and evidence-backed reopening.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Keep an item open until the closing gate binds a proof line to every point of its current done text. | X1 X2 |

Run the card check command and collect the evidence after deploy on the landed revision. Require green CI and review outside every writer family.

## Open questions

None.
