# LE-WINDOWS-PYTHON-CRASH-POPUP

plan_source: PLAN-pipeline-2026-12-17.v1.1.md §2 D-p, §3.3 A11, §6.3, §7, §12 A11/A14 and MAP2-plan-to-keeper.md
base commit: green main containing the bootstrap, or its pushed accepted head per D-7251. Repository inspection pinned to 9b942c361cfe597f91bce5c4d73be8ab06c5d430
card SHA-256: 7e6cfe72a5041005074bc55add4abf611fa93b7d2b5eb58575232f0bfc138e5c
tree SHA-256: d90a4f1b533bea06303a9f35110d58b93fb6f2d3b399ba9b4de71de3bcbf2a6a
evidence_after_deploy: sanitized triggering-workload replay receipt and linked A14 comparison-week summary

## Objective

Identify the faulting Python process and ancestry for a reproduced Windows popup, then verify the same workload produces zero matching popups after a reversible correction.

## Decision sources

- Accepted plan §2 D-p, §3.3 A11, §6.3, §7 and §12 A11/A14, and LE-WINDOWS-PYTHON-CRASH-POPUP in the dispatch batch. D-p covers the already-enabled Python WER dumps. R1 and r8–r9 reviews require fault module, ancestry, an actual reproduction and separate approval for new process auditing. D-y rules out permission changes and deletion of user data.
- Start on green main after PIPELINE-REVIEW-SLOT-BOOTSTRAP, or on its pushed accepted head per D-7251. The workstation spawner session owns already-enabled WER collection, existing OpenCode service logs and existing ancestry logs. The candidate OpenCode serve parent and MCP children are a hypothesis. The planning checkpoint's later 92-second sample saw eight process creations from that service tree, attributed most churn elsewhere and found no confirmed restart loop. It also reported zero dumps and limited popup coincidence with MCP startup. Report source, dated window, denominators and missing correlation. A14 (OPENCODE-SEAT-STARTS-NO-MCP-SERVERS) supplies the seat comparison and A13 supplies separate telemetry.
- The base repository has `rust/plangraph-cli/src/evidence.rs:14–29` for an explicit offline evidence directory. The workstation spawner session running A14 produces a separate comparison-week summary from existing service/ancestry logs, workload observations and popup counts under plan §12 A14 and `keeper-batch-rest.v1.yaml:393`. The offline checker consumes its exported summary. Collection remains with the workstation session.

## State and ownership

Define schema 1 evidence JSON supplied by the workstation operator in an explicit bundle directory. The manifest contains baseline and post-change workload identities and versions, exact matching argv fingerprints, positive invocation counts, UTC observation boundaries, collection-enabled checks, matching popup count, matching dump entries with code/module, existing ancestry entries keyed by process ID plus start time, and reversible configuration change and rollback verification IDs. The operator validates and retains private originals and supplies bounded, redacted derivatives. PID without overlapping lifetime is insufficient because Windows reuses process IDs. Link to evidence IDs instead of copying real identifiers or logs into Git.

The A14 producer exports a version 1 JSON comparison summary containing a private evidence ID, cohort and intervention revision, source coverage, UTC bounds for the seven-day comparison, monitored workload counts, process creation counts and rate by group, and distinct browser and Python popup counts. Include the same fields for the A14 comparison baseline. Use the existing process and popup observations with stated denominators and missing intervals. The A11 manifest references the relative summary file and its SHA-256. The offline result links its evidence ID, window, coverage and aggregates, with a separate pending status for missing or incomplete comparison evidence.

The offline validator reads regular files only and does not change hosts. The operator owns the config snapshot and rollback. Crash or missing correlation leaves the item open and no service-change recommendation. Once correlation is established, change the smallest owned source configuration, validate a dry control first, apply the reversible change only with the operator's authorization and keep the existing dump collection active. Restore the prior configuration if the workload fails, service health regresses or a matching popup recurs. New process auditing requires separate approval even when existing sources fail to capture the popup.

## Call paths

For diagnosis use only approved dumps, existing service/ancestry logs and the triggering workload. Match Python process identity and start time, faulting module and exception to the popup. Use existing logs to verify or reject OpenCode serve ancestry and whether the same process was repeatedly targeted or normally torn down. A chrome-headless or other executable is comparison evidence, outside the Python popup count. Compare the same completed workload with collection active, for at least the baseline's observed duration and invocation count. Validate the resulting bundle using `plangraph evidence windows-popup-check DIR` as an offline check. Malformed, incomplete or ambiguous evidence emits a typed pending result and nonzero exit. Confirm zero matching post-change popups with complete observation.

## Reuse

Reuse `evidence.rs::run` and its safe local-file resolution. Reuse Windows Error Reporting collection already enabled by the operator and existing service, ancestry and workload logs. Do not add a second collector or an automatic service mutation.

## Tests

- `popup_evidence_requires_same_trigger_and_correlated_fault` calls the compiled evidence CLI using a synthetic matched control, mismatch on process start/module, missing dump and idle-window-only candidates. Existing CLI lacks a matching evidence command.
- `popup_evidence_rejects_recurrence_or_missing_collection` drives the same command with recurrence, shorter coverage, changed workload and absent collection controls. Verify the matched baseline, completed same workload and zero matching post-change popups yields a receipt.
- `popup_evidence_links_a14_comparison_week` drives the offline CLI with a valid workload result and a synthetic A14 summary. Assert separate churn and browser/Python count fields. Missing, tampered and incomplete summaries leave the comparison pending while retaining the triggering-workload result.
- `windows_python_popup_trigger_replay` is the workstation-owned live check of captured triggering workload before and after the smallest proven source fix. Record invocation count, duration and comparable logs. No diagnosis or live proof from synthetic fixtures.

## Non-goals

No new process-audit setting, fleet-wide pop-up mitigation, general Windows cleanup or claim that all OpenCode starts produce crashes.

## Acceptance

Run the card tests. After operator capture run `plangraph evidence windows-popup-check BUNDLE_DIR` on the explicit evidence bundle. Attach the triggering-workload result and the linked A14 weekly churn and two popup counts. Treat missing fault correlation or missing comparison coverage as pending for the corresponding acceptance requirement. The live triggering-workload replay remains an independent control.

## Write set

The card and tree name the complete implementation write set, including mapped documentation and tests. The card's check command is the local mechanical acceptance.

Ship with: none (workstation-owned diagnosis and reversible validation)
