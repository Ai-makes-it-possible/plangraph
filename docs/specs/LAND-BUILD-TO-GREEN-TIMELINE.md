# LAND-BUILD-TO-GREEN-TIMELINE

plan_source: Accepted pipeline plan v1.1, T1 (§3 and §7, I-04). Keeper key confirmed against the captured item index.

base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430 (main, D-7251)

card SHA-256: a2b18f8776967c6f1df0e56ae1641579c262cf6dee9b8f817c32e953e799aac3

tree SHA-256: cfbe2335e85c32aa7e5c5ae7e7188f594c2084bd7003d2daad26e9bc65dad1ae

evidence_after_deploy: Replay the bounded repair and first landing cases from a protected bundle by argument, attach mode coverage, timestamp gaps, gate refusals and alert-to-action receipts.

## Objective

Reconstruct the first I-04 ready-to-main trace pair per evidenced work mode with explicit coverage gaps and alert actions.

## Decision sources

- Accepted plan §3 T1, §7, MAP2 T1, D1b I-04 and plan reviews r2–r3 constrain the first slice to an offline replay. Preserve the prior spec at `a91ec295f` and the live timeline path in `rust/plangraph-cli/src/landing_report.rs::run`. Collect one landed batch and one repair per evidenced `batch` and `piecewise` mode, using the first landing and repairs #1429 and #1435 as initial candidates. Choose the earliest independently verified main merge in each cell, sort ties by PR then full head, and report candidate counts and exclusions for all four cells. Persisted effective `plan.work_mode` (`rust/pg-spawnd/src/placement.rs:230`) resolves configured `auto`. Missing or conflicting effective mode is unresolved with its own coverage entry.
- Authoritative inclusion is an exact repo/PR/candidate head/main merge record plus a member manifest of each full project/item key and included source head, evidenced by the train inclusion receipt or repair's exact selected commit and Plan-Item trailer. Use that key and repo to select the last applicable Keeper ready episode observed by the evidenced main merge, retaining its lower and upper observation times from `rust/plangraph-cli/src/throughput/readiness.rs:24,304`. Exclude observations across a gap, subsequent blocked transition or ambiguous repeated episodes. Report per-item ready-to-main bounds `merge - upper` and `merge - lower`. For a fully covered batch also report all-items-ready bounds using the maximum lower and maximum upper. PR/head acceptance and optional PR green from `rust/plangraph-cli/src/land/waiting.rs:18` are separate milestones. Keep the exact main merge and first successful CI on that merge separate again using `landing_report.rs::green_main`.
- Treat Keeper stage attempt, spawner run and GitHub CI attempt as separate identities. The exported spawn attempt ID is the run ID (`rust/pg-spawnd/src/attempt_outcome.rs:173`). Link an included source head/key to a spawner run only with exact run/card/head evidence and link specific in-run retries by their recorded attempt index or job ID. Match GitHub CI jobs to the exact candidate or merged head with completed GitHub run `id` and `run_attempt`. Validate the encoded Keeper CI stage attempt against checked `run_id × 1000 + run_attempt` and the imported jobs (`rust/plangraph-cli/src/landing_ci.rs:60`). Other Keeper stage/gate attempts require a same-owner recorded attempt receipt. Preserve multiple evidenced failed and successful attempts. Missing, contradictory or multiply matched identity yields named coverage gaps, with no join by timestamp or nearest head.

## State and ownership

The telemetry operator supplies a read-only `manifest.json` v1 and relative, SHA-256-bound input members. Each case declares repo, project, PR, candidate and main merge heads, case kind, configured mode, included member keys/source heads, and record or receipt IDs supporting inclusion. Collect existing inputs as follows.

- Keeper `land timeline` supplies unmodified `train`, `stages`, `jobs`, `accepts` JSON. The throughput DB supplies readiness rows with `repo,item,observed_at,previous_at,lower_at,became_ready` and their observation windows, cursor and gap flags. The operator exports these as JSON rows in UTC milliseconds with source table/record IDs.
- The supervisor supplies `record.json` with run ID, head/card and effective plan, attempt index/job ID where present, and any published attempt output. The forge/landing exporter supplies exact PR merge attribution, included member receipt and completed CI runs/jobs with repo, head, `id`, `run_attempt` and times. The operator's crosswalk rows name case/member, spawner run and optional retry index/job, Keeper stage and attempt, and any GitHub run pair, with a producer receipt reference for every stated link. The normalizer verifies each link against its cited members. A relation between a writer run and a CI attempt exists only where the inclusion and CI receipts substantiate each side.
- The command recorder supplies gate receipts with source ID, repo, head, stage attempt or explicit absence, timestamp, exit status, and exact reason from `review_gate.rs::check` or train admission. The oversight export reads open and cleared documents through `rust/plangraph-cli/src/oversight/inbox.rs:250`; the normal list filters out some cleared findings at line 179. Include raw finding states and stored acknowledgements (`finding.rs:60`). The authorized telemetry operator collects separate action receipts keyed by finding ID and ack item or fix reference, with action kind, repo, subject head, actor/time, disposition and verifiable item event or exact fix-commit/forge reference. An acknowledgement alone supplies linkage. Emit missing ack, missing action receipt or unverified disposition as distinct gaps.
- The manifest marks unavailable sources explicitly. The reader bounds file sizes, rejects escape and bad digests, deduplicates identical source ID/digest pairs, and reports conflicting IDs as ambiguous. Source files remain read-only across retry, failure and cancellation.

## Call paths

Extend `plangraph landing report OWNER/REPO --telemetry --bundle DIR` under the existing report command, with the offline branch ahead of live calls. Add `plangraph landing report OWNER/REPO --telemetry-export-inbox --state DIR` to emit the typed findings from the operator's copied oversight store through `Store::read`; action receipts remain separately supplied from verified evidence. Output per-case readiness bounds, PR readiness/acceptance milestones, attempt crosswalk and coverage, queue/refusal and retry stages, merge and exact green-main. Preserve failed attempts and alerts including cleared ones. Missing stages do not erase independently proved interval bounds. The schema allows optional host-load members produced by A13, without making them necessary to run T1. Keep later cohort ranking and prospective ingest outside this slice.

## Reuse

Reuse `src/plangraph/keeper/store_merge_locks.py::_landing_timing` and `store_card_updates.py::spawn_attempts` as captured producers, `rust/plangraph-cli/src/landing_report.rs::green_main` for exact successful CI attribution, `rust/plangraph-cli/src/land/timeline.rs::critical_path` for complete attempt intervals, and `rust/plangraph-cli/src/oversight/inbox.rs::Inbox::ack` for alert action links. MAP2 points to `5be1a6ec8`, an unlanded Keeper event-scanner projection. The offline replay reads producer records already on main and needs no copy or dependency on that projection. The host-load companion supplies optional context for protected bundles.

## Tests

- `i04_replay_landed_and_repair_in_each_evidenced_mode` drives the public report with all four mode/case cells and two qualifying candidates in a cell. Assert earliest verified merge, all candidate counts, every bounded interval and a fixture where item readiness and PR readiness disagree. Include a separate configured-auto case without a persisted effective choice and report it as unresolved.
- `i04_replay_joins_distinct_writer_keeper_and_ci_attempts` drives the public report with a red attempt before a good one and CI reruns sharing a run ID. Assert exact head, stage encoding, job ID, gate reason and action link. Add ambiguous duplicate/missing retry evidence and require named gaps without guessed links.
- `i04_replay_exports_and_verifies_a_cleared_alert_fix` runs the inbox export from a synthetic Store with open and cleared findings, replays a cleared ack whose fix is verified from the action record, and tests a link without action proof.
- `i04_replay_reports_ambiguous_or_missing_timestamps` checks missing or gapped readiness, incorrect/unpinned main head, an unrelated item episode, orphaned ack, out-of-order stage clocks and deterministic output. `i04_replay_refuses_bundle_escape_without_live_access` checks escaping members and mismatched digest. Keep existing batch/day and exact green-main fixtures.

## Non-goals

Keep the trial descriptive. Existing live timeline and governance producers retain authority. Future cohort ranking and prospective ingest have separate acceptance criteria.

## Acceptance

Run the card's focused Rust target. Invoke the installed report on one protected bundle with the selected cohort, and attach its sanitized report even where named modes or timestamps are unavailable.

The card and tree name the complete implementation write set. Add source-to-doc mappings for the new Rust paths. The implementation uses synthetic fixtures. A protected replay bundle remains outside the repository. Any protected gate-path edit requires `Gate-Edit: D-7247`.

Ship with: HOST-LOAD-TELEMETRY
