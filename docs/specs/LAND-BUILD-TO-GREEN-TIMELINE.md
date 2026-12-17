# LAND-BUILD-TO-GREEN-TIMELINE

plan_source: Accepted pipeline plan v1.1, T1 (§3 and §7, I-04). Keeper key confirmed against the captured item index.

base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430 (main, D-7251)

card SHA-256: 25f0c8c9b870bd6e870855075fddf860cb93a432874db49d74842d089658739a

tree SHA-256: 39e2c54eb7ee670d882c9fe4f95976a29a0414a465abdc62846c4aaf0d813e4c

evidence_after_deploy: Replay the bounded repair and first landing cases from a protected bundle by argument, attach mode coverage, timestamp gaps, gate refusals and alert-to-action receipts.

## Objective

Reconstruct the first I-04 ready-to-main trace pair per evidenced work mode with explicit coverage gaps and alert actions.

## Decision sources

- This extends the prior spec at `a91ec295f`, preserving its exact attempt, coverage and duplicate-source requirements. Accepted plan §3 T1, §7, MAP2 T1, D1b I-04 and plan reviews r2–r3 narrow this first slice to offline replay. The keeper digest lists stage schema, producer and critical-path items plus GO evidence collection. Consume only recorded main-base outputs for this slice. Availability of additional GO observations is reported as coverage and does not gate the replay. Preserve the live Keeper timeline path in `rust/plangraph-cli/src/landing_report.rs::run`.
- Take one landed batch and one repair per evidenced work mode (`batch` and `piecewise`), using the first landing and repairs #1429 and #1435 as the initial cohort when their records qualify. Match validated effective mode and attempt through the captured run/card trace. Publish all expected mode/case cells with evidence, `uncovered`, or a reason for inability to classify. Classify `auto` only if a persisted effective `batch` or `piecewise` choice resolves it. Never infer mode from labels or title. Choose the earliest verified main merge in each cell to break ties and report all candidate counts.
- Use readiness event time from the scoped throughput readiness source (`throughput/readiness.rs`) or the pinned readiness observation (`oversight/checks/ready.rs::observe`), and the main merge time from the captured train/PR attribution. Keep writer ACCEPT and exact green-main as separate milestones using `landing_report.rs::green_main`. Qualify main merge by exact head and included work identity. Join alert and action via finding ID plus its explicit ack item or fix reference. A missing ack, action record or disposition is reported separately. Capture the refusal emitted by `rust/plangraph-cli/src/review_gate.rs::check` or by the train admission command together with exit status, observation time, candidate head and attempt. The bundle preparer supplies the command receipt as a typed JSON source row and retains the existing reason text verbatim. Missing captures remain uncovered.

## State and ownership

The operator or telemetry owner packs a read-only `manifest.json` version 1 plus per-case JSON in the supplied bundle directory. The manifest declares project, cohort label, case kind, mode, relative record filenames and per-file digests. Each case descriptor contains `repo`, `pr`, `head`, `included_keys`, `case_kind`, `work_mode`, `case_id` and named source members. The Keeper land handler supplies the unmodified `timeline` response (`train`, `stages`, `jobs`, `accepts`). The executing supervisor supplies captured run records and effective run mode. The readiness projection supplies dated subject/head observations. The command recorder supplies gate receipts (`source_id`, `repo`, `head`, `attempt`, `at_ms`, `status`, `reason`). The oversight inbox export supplies its finding and acknowledgement docs with ID, subject, action reference and time. The operator records explicit source absence in the manifest. The normalizer owns versioned source and receipt IDs, exact repo/PR/head/attempt joins, timestamps in UTC milliseconds and coverage. Identical source records collapse by ID and digest. Conflicting records for one source ID produce explicit ambiguous coverage. Canonicalize paths within the bundle and refuse escapes or invalid manifests. Use bounded reads. A crash or retry leaves source data untouched. Reports go to stdout, and the fixture path performs no live reads.

## Call paths

Extend `plangraph landing report OWNER/REPO --telemetry --bundle DIR` through the same command owner as existing live batch and day reports. The bundle path reads captured records and reports per-case readiness, gate queue/refusal and retry, merge and green-main intervals and exact delays, with timestamps or null plus a coverage reason. Preserve red attempts and observed alert actions beside successful attempts. Missing intermediate stages do not erase an independently evidenced ready-to-main interval. Case windows and included subjects appear in the report. Draft 1's live telemetry ingest and new Keeper DDL remain outside this offline slice. Keep any later prioritization cohort separate with blocked and unlanded work, comparable stage coverage and cost, and owner priorities for insufficient data.

## Reuse

Reuse `src/plangraph/keeper/store_merge_locks.py::_landing_timing` and `store_card_updates.py::spawn_attempts` as captured producers, `rust/plangraph-cli/src/landing_report.rs::green_main` for exact successful CI attribution, `rust/plangraph-cli/src/land/timeline.rs::critical_path` for complete attempt intervals, and `rust/plangraph-cli/src/oversight/inbox.rs::Inbox::ack` for alert action links. MAP2 points to `5be1a6ec8`, an unlanded Keeper event-scanner projection. The offline replay reads producer records already on main and needs no copy or dependency on that projection. The host-load companion adds context to future protected bundles, with no shared required input for this slice.

## Tests

- `i04_replay_landed_and_repair_in_each_evidenced_mode` drives the public landing report with a synthetic bundle containing a landed batch and repair, with a red attempt before an exact green attempt and an acknowledged alert. Assert each observed interval, gate reason, CI attempt and linked action, and explicit uncovered cells.
- `i04_replay_reports_ambiguous_or_missing_timestamps` supplies missing readiness, duplicate and conflicting event IDs, incorrect or unpinned main head, orphaned ack, missing mode and out-of-order stage clocks. Check named gaps and ambiguity, preserved failed attempts and deterministic output.
- `i04_replay_refuses_bundle_escape_without_live_access` exercises the public CLI with an escaping member and bad digest. Keep existing batch/day and exact green-main fixtures passing.

## Non-goals

Keep the trial descriptive. Existing live timeline and governance producers retain authority. Future cohort ranking and prospective ingest have separate acceptance criteria.

## Acceptance

Run the card's focused Rust target. Invoke the installed report on one protected bundle with the selected cohort, and attach its sanitized report even where named modes or timestamps are unavailable.

The card and tree name the complete implementation write set. Add source-to-doc mappings for the new Rust paths. The implementation uses synthetic fixtures. A protected replay bundle remains outside the repository. Any protected gate-path edit requires `Gate-Edit: D-7247`.

Ship with: HOST-LOAD-TELEMETRY
