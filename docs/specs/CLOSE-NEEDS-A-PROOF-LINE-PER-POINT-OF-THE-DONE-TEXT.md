# CLOSE-NEEDS-A-PROOF-LINE-PER-POINT-OF-THE-DONE-TEXT

- plan_source. SHA-256 999ca3f5601a7907d70aacf5c725cbcade35faef816effd9568efda8702c23c9 of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. 00bbc68f1c83813f76f2d401d623d1105da51bb7d05bad35e9f9f623493f0f23
- tree SHA-256. 7bd8f201fdee779d9cbc3dff879824b34b7da6d67947aaffa7427e69208ff726
- evidence_after_deploy. Read the first 30 closes after switching on the gate and record zero false closes. Show one merged-but-held item and its eligible dependent.

## Dispatch prerequisites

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

Use the ordered `done_criteria` text and bind each verified line to its item, definition revision, point index and exact point text. Reuse the `done.d` layout and splitter described by `docs/specs/MERGE-NAMES-THE-PROOF-OF-EVERY-DONE-POINT.md`. A test line names a source file and line, exact test identity and trusted green run covering the landed head. Confirm the test exists at the landed main object and appears in that run. Live lines include time, host and observation tied to the landing, strictly after the merge. A decision line cites an authorized matching decision. A decision row alone closes only decision items. Deployment evidence satisfies deployment points only.

## State and ownership

Collect immutable proof facts outside the writer lock and compare the criteria and landing under the final write transaction. Missing, unavailable or stale proof keeps merged state visible to dependents and reports `merged, proof missing` with point names. Preview and apply share the same judgment. Reviewers judge the sufficiency of each proof.

## Call paths

- E1. Run one Rust gate on scheduled automatic close, named/manual close, ordinary finish and decision close. Use `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/delivery.rs::delivery_proofs` and `frozen_apply.rs::write` for both automatic paths, and bind the Store verbs at `python/daemon.rs::run_keeper_daemon`. Use `merge_close.rs::page_text` and `refresh_preview/report.rs::attach_dispositions` for reporting. Exercise the authenticated API directly for each path.

## Reuse

The prior parser is locally recoverable from before `b2172e7d6`, which withdrew the incomplete proof gate. Use one parser and proof contract with MERGE-NAMES-THE-PROOF-OF-EVERY-DONE-POINT. O15 covers named decisions and verified runs beyond that spec. Reuse `decision_row.rs::check_row` and existing CI and live observation sources.

Add exact source mappings using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. `rust/worker-core/src/done_proofs.rs` maps to `docs/keeper/merged-close.md`.

## Tests

- X1. E1, changed. cargo target plangraph-cli::merge_close::all_close_doors_name_the_unproved_point. Asserts B1's four closure paths retaining a merged item and naming point three of three with two valid lines.
- X2. E1, changed. cargo target plangraph-cli::merge_close::proof_rows_bind_to_green_main_and_post_merge_live_evidence. Asserts B1's missing test, wrong or failed run, old live line, deploy-only proof, changed criteria and the all-valid control.

## Non-goals

Propose `AUDIT-PRIORITY-CLOSES-AGAINST-DONE-TEXT` for GPT review in groups of 40 of priority 10 and 9 closes since December 1 and evidence-backed reopening.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Keep an item open until the closing gate binds a proof line to every point of its current done text. | X1 X2 |

Run the card check command and collect the evidence after deploy on the landed revision. Require green CI and review outside every writer family.

## Open questions

None.
