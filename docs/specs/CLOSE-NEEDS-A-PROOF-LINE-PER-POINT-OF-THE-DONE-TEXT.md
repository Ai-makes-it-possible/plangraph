# CLOSE-NEEDS-A-PROOF-LINE-PER-POINT-OF-THE-DONE-TEXT

- plan_source. SHA-256 999ca3f5601a7907d70aacf5c725cbcade35faef816effd9568efda8702c23c9 of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. b439dfce6e8c26e1a04110b8bf63d5285404399ca7c21af1bdf0df249b35321e
- tree SHA-256. 802e8a1b8d87110507fccad32f7842b824575b2953aec405013d23cf5b2198ce
- evidence_after_deploy. Read the first 30 closes after switching on the gate and record zero false closes. Show one merged-but-held item and its eligible dependent.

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

Use the ordered `done_criteria` text and bind each verified line to its item, definition revision, point index and exact point text. Reuse the `done.d` layout and splitter described by `docs/specs/MERGE-NAMES-THE-PROOF-OF-EVERY-DONE-POINT.md`. Keep the prerequisite’s `done.d/<project>/<ID>.toml`, point splitter and `path::name` syntax. Resolve the declaration line at the immutable main object for the diagnostic `file:line`; the author supplies the test name and the decimal `green_run` workflow run ID in the matching `[[point]]` table. Bind the latter to the exact tested revision and verify the resolved test ran green. Reuse the live receipt for each live point and require an observation tied to the landing with time and host strictly after merge. A decision-backed point uses `state = "decision"` and the authorized decision ID in `proof`. A live point retains `state = "live"`; use its per-point Keeper evidence receipt at close time. Extend the shared reader so early review can display pending run/live evidence before merge and Keeper alone verifies its completion. Decision proof references the authorized decision and the point it proves. A decision row alone can satisfy a decision-only item. Deployment evidence can satisfy only a deployment point. O15 supersedes the prerequisite’s `done.d/README.md` activation rule and named-decision exemption for Keeper close attempts once this gate is enabled. Keep that base-commit switch for the prerequisite’s pre-merge feedback, including old-range rendering. The same proof form applies to a manual or decision close. For an item without a landing, use the explicitly pinned default-branch revision for test or file proof and require live evidence after that revision was accepted for the close.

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
- X2. E1, changed. cargo target plangraph-cli::keeper_close_proofs::proof_rows_bind_to_green_main_and_post_merge_live_evidence. Asserts B1's missing test, wrong or failed run, old live line, deploy-only proof, changed criteria and the all-valid control.

## Non-goals

Propose `AUDIT-PRIORITY-CLOSES-AGAINST-DONE-TEXT` for GPT review in groups of 40 of priority 10 and 9 closes since December 1 and evidence-backed reopening.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Keep an item open until the closing gate binds a proof line to every point of its current done text. | X1 X2 |

Run the card check command and collect the evidence after deploy on the landed revision. Require green CI and review outside every writer family.

## Open questions

None.
