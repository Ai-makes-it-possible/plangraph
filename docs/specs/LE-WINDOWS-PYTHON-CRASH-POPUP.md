# LE-WINDOWS-PYTHON-CRASH-POPUP

plan_source: PLAN-pipeline-2026-12-17.v1.1.md §2 D-p, §3.3 A11, §6.3, §7, §12 A11/A14 and MAP2-plan-to-keeper.md
base commit: main at 9b942c361cfe597f91bce5c4d73be8ab06c5d430
card SHA-256: 31b79e98f7333cb3296ce1ca6393fa3c94b1413c02003b562b5efd1c002e7073
tree SHA-256: b0ca8e7ac267fe37f875a4373e11c500dd80aa480ab004171412aece614d6d6d
evidence_after_deploy: sanitized correlated baseline and post-change workload replay receipt

## Objective

Identify the faulting Python process and ancestry for a reproduced Windows popup, then verify the same workload produces zero matching popups after a reversible correction.

## Decision sources

- Proposed new keeper key LE-WINDOWS-PYTHON-CRASH-POPUP from MAP2 §1 and §3. Accepted plan §2 D-p, §3.3 A11, §6.3, §7 and §12 A11/A14. D-p covers the already-enabled Python WER dumps only. R1 and r8–r9 reviews require fault module, ancestry, an actual reproduction and separate approval for new process auditing. D-y rules out permission changes and deletion of user data.
- Start on main. The workstation spawner session owns already-enabled WER collection, existing OpenCode service logs and existing ancestry logs. The candidate OpenCode serve parent and MCP children are a hypothesis. The planning checkpoint's later 92-second sample saw eight process creations from that service tree, attributed most churn elsewhere and found no confirmed restart loop. It also reported zero dumps and limited popup coincidence with MCP startup. Report source, dated window, denominators and missing correlation. A14 is separate containment for OpenCode review directories, and A13 is separate telemetry.
- The base repository has `rust/plangraph-cli/src/evidence.rs::run` for offline evidence validation, with explicit input directory. It has no popup evidence schema or approved collector for this external service. Keep collection in the workstation session. Add the offline evidence check only.

## State and ownership

Define schema 1 evidence JSON supplied by the workstation operator in an explicit bundle directory. The manifest contains baseline and post-change workload identities and versions, exact matching argv fingerprints, positive invocation counts, UTC observation boundaries, collection-enabled checks, matching popup count, matching dump entries with code/module, existing ancestry entries keyed by process ID plus start time, and reversible configuration change and rollback verification IDs. The operator validates and retains private originals and supplies bounded, redacted derivatives. PID without overlapping lifetime is insufficient because Windows reuses process IDs. Link to evidence IDs instead of copying real identifiers or logs into Git.

The offline validator reads regular files only and does not change hosts. The operator owns the config snapshot and rollback. Crash or missing correlation leaves the item open and no service-change recommendation. Once correlation is established, change the smallest owned source configuration, validate a dry control first, apply the reversible change only with the operator's authorization and keep the existing dump collection active. Restore the prior configuration if the workload fails, service health regresses or a matching popup recurs. New process auditing requires separate approval even when existing sources fail to capture the popup.

## Call paths

For diagnosis use only approved dumps, existing service/ancestry logs and the triggering workload. Match Python process identity and start time, faulting module and exception to the popup. Use existing logs to verify or reject OpenCode serve ancestry and whether the same process was repeatedly targeted or normally torn down. A chrome-headless or other executable is comparison evidence, outside the Python popup count. Compare the same completed workload with collection active, for at least the baseline's observed duration and invocation count. Validate the resulting bundle using `plangraph evidence windows-popup-check DIR` as an offline check. Malformed, incomplete or ambiguous evidence emits a typed pending result and nonzero exit. Confirm zero matching post-change popups with complete observation.

## Reuse

Reuse `evidence.rs::run` and its safe local-file resolution. Reuse Windows Error Reporting collection already enabled by the operator and existing service, ancestry and workload logs. Do not add a second collector or an automatic service mutation.

## Tests

- `popup_evidence_requires_same_trigger_and_correlated_fault` calls the compiled evidence CLI using a synthetic matched control, mismatch on process start/module, missing dump and idle-window-only candidates. Existing CLI lacks a matching evidence command.
- `popup_evidence_rejects_recurrence_or_missing_collection` drives the same command with recurrence, shorter coverage, changed workload and absent collection controls. Verify the matched baseline, completed same workload and zero matching post-change popups yields a receipt.
- `windows_python_popup_trigger_replay` is the workstation-owned live check of captured triggering workload before and after the smallest proven source fix. Record invocation count, duration and comparable logs. No diagnosis or live proof from synthetic fixtures.

## Non-goals

No new process-audit setting, fleet-wide pop-up mitigation, general Windows cleanup or claim that all OpenCode starts produce crashes.

## Acceptance

Run the card tests. After operator capture run `plangraph evidence windows-popup-check BUNDLE_DIR` on the explicit evidence bundle and attach the sanitized summary. If current dumps/logs cannot correlate the fault and ancestry, keep the item pending. Recommend using the established dump and existing log path until a triggering capture is obtained. Request additional process auditing only if the existing path remains insufficient and the owner separately approves it.

## Write set

The card and tree name the complete implementation write set, including mapped documentation and tests. The card's check command is the local mechanical acceptance.

Ship with: none (workstation-owned diagnosis and reversible validation)
