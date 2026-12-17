# HOST-LOAD-TELEMETRY

plan_source: Accepted pipeline plan v1.1, A13 (§12). Proposed keeper key.

base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430 (main, D-7251)

card SHA-256: d6fae69c54b49fa8570ffe1143730ea0703dc990fe12acd21526d587728476b6

tree SHA-256: 44516b2260767dfa465d6d4a2e9a2e33c2e689573009caf509037f1d8ddc2042

evidence_after_deploy: Verify two consecutive installed 60-second windows per OS after baseline, confirm keeper collection, and attach sample coverage, group CPU, process/task rates and restart deltas.

## Objective

Surface per-host process creation rates, CPU by program group and restarting units in the existing oversight pass.

## Decision sources

- Accepted plan §12 A13 adds three host load facts to the T1 telemetry group. Plan §1 B19 and M2/M2-ws give different host/time samples. Resolve the local registry file through `deploy_manifest/report.rs::config`, validate it through `HostRegistry::load` and bind `self_host().id` and the declared OS to the executing platform (`rust/worker-core/src/hosts.rs:127,194`). A Windows worker and its Linux guest use distinct registered scopes. Missing, ambiguous or OS-mismatched identity reports uncovered without recording a sample under an alias or `local`. `host_probe.rs:160` accepts a caller's ID and `oversight/mod.rs:104` uses names from the environment, so neither supplies identity authority for this check.
- On Linux use `/proc/stat` `processes` delta as kernel task creations. Set process-only rate to null with coverage `unsupported_process_source` on this release. `rust/worker-core/src/host_probe.rs:12` supplies neither counter nor a process-only event stream. On Windows choose `off` (default), `security` or `sysmon` in trusted host configuration. The latter two read only already enabled and authorized Security 4688 or Sysmon 1 events. The observation records channel, log generation, last processed record ID and window timestamps. Deduplicate IDs within a complete interval. Disabled, denied, dropped, truncated or reset channels return unknown coverage and rebase with a reason without inferring creations from process count.
- For CPU, delta cumulative user+system time using PID and start counter, with normalized executable groups and separate aggregate denominator. Use Linux process stat and Windows process CPU/start properties via the bounded host command at `rust/worker-core/src/host_command.rs::output`. Record uncertainty for short-lived processes in unattributed CPU and coverage. Report systemd unit monotonic restart deltas on Linux, and proved SCM service restart transitions from the authorized System log on Windows. Use only unit IDs from the trusted allowlist. Reports carry fixed group labels and approved unit labels, without arguments or private paths.

## State and ownership

The local oversight runner keeps a versioned atomic checkpoint per canonical host ID and OS, under the existing runner lock. It records boot/generation, monotonic interval boundaries, UTC collection time, counters, bounded CPU identities and source-specific cursor/coverage. Advance each cursor only for a complete read. First sample, reboot, reset and gaps rebase the affected counter with a reason and preserve valid facts from other sources. Key local and collected report rows and findings by host/OS plus source/interval or unit ID. Unknown or partial coverage never resolves a prior warning. Commit the checkpoint and the worker's ordered publication log as one atomic state update. Record each scheduled observation as a v1 row with host, OS, collector stream generation, strictly increasing sequence, interval bounds, coverage by source, normalized metrics and the evidence to open or resolve that window's warnings. Persist the stream generation across service restart and OS reboot. A missing or replaced log starts a new stream and reports a gap. Retain the newest 10,080 scheduled window rows, keyed by generation and sequence. A collector beyond retention gets the earliest available sequence and an explicit coverage gap. Duplicate source/interval receipts collapse by digest. A checkpoint mismatch after host change starts a new baseline. A protected replay bundle may carry source readings for offline investigation and produces only a sanitized summary.

## Call paths

Keep the keeper's existing scheduled oversight service (`deploy/systemd/plangraph-oversight-check.timer:5`, `deploy/manifest.toml:256`). Add a separate worker host-load service and Linux/WSL user timer that invokes it once a minute with no randomized delay, plus a Windows Scheduled Task template with a one-minute repetition, single instance and bounded runtime. Register the Linux/WSL unit for the worker and WSL roles in the deploy manifest. Register the Windows template with `plangraph oversight host-load install`, reusing the existing Windows scheduled-task registration convention in `src/plangraph/spawner/stall_watchdog.py:452`. The timer/task invokes `plangraph oversight run --due host.load`, a due-only check selection through the existing runner. Keep `run --check host.load` for forced diagnostics. Forced diagnostics use the same evaluator with read-only baseline access. They do not advance the scheduled cursor or alter the consecutive-window history. Measure each scheduled interval using actual monotonic elapsed time, and mark missed windows as gaps. Skip overlapping scheduled runs. Publish per-source observations and finding transitions in the normal report and persist the scheduled windows in the worker log. Forced diagnostics leave the log and its cursor unchanged. There is no inner polling.

Add `plangraph oversight host-load show --json` on the worker for the latest three windows, and `--after CURSOR` for an ascending page of up to 120 windows after a `{generation,seq}` cursor. Export host, OS, stream generation, earliest/latest sequences, gap reason, page cursor and `more`. A zero cursor requests the earliest retained page. The keeper uses the paged form through registry-selected, bounded `worker-core::host_command::ssh`, persists a cursor per host and OS and handles backlogs across scheduled polls. Use the same `oversight/mod.rs` as T1 while preserving T1's read-only inbox export. Verify host/OS, generation, ordering and duplicates before importing through the existing inbox. Replay every covered window in order, using its original timestamps, even when the warning has already cleared on the worker. Use distinct Linux task-churn and process-only warnings. Open deduplicated warnings for at least three restarts of one unit in two covered consecutive windows or at least twenty creations/sec in each of two covered consecutive windows. Clear only on covered recovery under the existing inbox policy. A missing, stale or mismatched response gives named coverage and leaves the cursor and findings alone. When the worker reports a retention gap or stream reset, record the gap, reset consecutive-window evidence and keep prior warnings open until covered recovery.

For retry safety, persist the last applied source sequence per affected finding in the same finding update under the existing inbox lock (`oversight/inbox.rs:265–291`). Commit the keeper cursor only after validation and durable application of all updates for that window. After interruption, skip matching already-applied updates and finish the remainder before advancing, including any open-to-cleared file move. Read old findings with no source watermark. Retain original opening and clearing times in the inbox for T1's export even when both occurred between polls (`deploy/systemd/plangraph-oversight-check.timer:5–6`). T1 may attach the collected coverage and metrics as optional context.

## Reuse

Extend `oversight/checks/mod.rs::evaluate`, `oversight/runner.rs::run_checks` and `oversight/inbox.rs::observe_with_coverage`. Reuse the canonical host lookup in `deploy_manifest/report.rs:184`, OS compare from the registry row and bounded host commands. Keep one sampler for scheduled and forced calls. The existing `host_probe` remains a capacity/pressure source.

## Tests

- `host_load_distinguishes_cpu_workload_from_process_churn` drives the oversight runner with synthetic Linux and Windows samples, including separate guest and host windows, and verifies numeric group CPU, tasks/process rates, restarts and deduplicated findings for the correct identity.
- `host_load_recovers_baseline_after_reboot_and_event_gap` checks PID reuse, counter rollback, cursor wrap, first sample and restart. Missing/unauthorized process coverage stays null and blind input never clears a finding.
- `host_load_never_exports_command_line_or_full_path` drives the sampler and report with synthetic sentinels. Assert bounded capture, fixed grouping and short-lived CPU coverage.
- `installed_host_load_schedule_collects_two_consecutive_windows` drives the built public CLI using the generated Linux unit and Windows task argument lists. Use a fixture clock and fake OS readings to verify the baseline and two due 60-second windows, a too-early due skip and forced or missed schedule behavior. Import the worker export through the keeper collector with alias, explicit host/guest records, duplicate window, stale output and a mismatched host/OS.

- `keeper_poll_imports_churn_that_opens_and_clears_between_polls` drives the public collector and inbox at two keeper polls separated by the 30-minute schedule plus jitter. Run a two-window worker burst and sufficient covered recovery before the second poll, with at least three newer quiet windows. Assert that the historical warning is imported once with original opening/clearing times, survives the next poll and is exportable through T1. Simulate restart after a durable finding write but before cursor advance, a paged backlog, a retention gap and a stream reset. Verify replay deduplication and no clear from unknown coverage.

## Non-goals

Retain placement and admission policies. Keep audit configuration and any new privileged event subscription under the existing operator decision boundary.

## Acceptance

Run the worker-core target, plangraph-cli library oversight suite and public oversight integration target from the card. Verify the Linux/WSL service and Windows task both invoke two consecutive 60-second windows after baseline through the installed entry point, then verify the keeper digest carries separate canonical host/OS samples and restart/churn signals with coverage. For protected churn replay, the operator supplies `plangraph oversight host-load replay --bundle DIR` a v1 manifest containing relative hashed source members, a synthetic or protected registry snapshot, clock/boot sequence, channel cursors, counters, and case IDs. The replay uses the same sampler/collector interfaces with fixture sources. Attach only coverage, group CPU, process/task rates and restart deltas.

Add source-to-doc mappings for the new Rust paths. Use `Gate-Edit: D-7247` for protected gate-path changes.

Use the T1 inbox export in this shared telemetry PR. A13 owns the worker publication log and keeper collection cursor. Preserve T1 as a complete offline replay when host-load members are absent.

Ship with: LAND-BUILD-TO-GREEN-TIMELINE
