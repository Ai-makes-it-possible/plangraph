# LE-STALE-GIT-LOCK-STOPS-HOST-SYNC-UNSEEN

- plan_source. SHA-256 4eaf87f9425c26a29d1c0db92a443f780e8a82d870195e70eb700820d8496265 of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. faf1c7296357a62ccdadc7a35749b421ca3c952591963f87e127901b854c84c5
- tree SHA-256. c620c21a6338294f92af09287c8453cbd99bacb4bfefe4e40ac6fd6ee6dd2e92
- evidence_after_deploy. On one authorized host create a fixture lock in the release checkout for the next timer pass and retain its quarantine and successful install receipts.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Quarantine an abandoned host-sync index lock and surface a host that is over one release behind for an hour.

Serves. WISH-PIPELINE-RUNS-BY-ITSELF.

Chain. A main release triggers host sync, which checks the local lock before installing and reports fleet lag.

Takes in. Local checkout and lock identity, host release receipts.

Gives. Quarantine receipt, continued install and deduplicated lag finding.

Replaces. Manual lock removal and silent lag.

## Decision sources

Source summary. Pipeline-plan-1315 on December 26. Serves WISH-PIPELINE-RUNS-BY-ITSELF through GOAL-HOST-SYNC-STABLE.

Resolve the worktree-specific Git directory with Git plumbing before mutation. Only an ordinary `index.lock` older than 10 minutes can be quarantined. Compare device/inode and mtime from an opened file; inspect the process list for a living FD holder or living Git process in that checkout. A holder, young lock, changed identity, indeterminate process view or other lock refuses with a named reason. Revalidate identity and process evidence immediately before rename under the host-sync cycle lock. Use a unique timestamped destination outside the Git directory and no replace semantics. Never unlink the original as a recovery action.

## State and ownership

Record original path, age and preserved destination in the existing rollout log and receipt. Continue normal sync in the same pass. Determine lag from the latest verified local receipt and release inputs on the pinned main history. Keep first seen across runs with recorded coverage. Emit one current finding per host only after strictly more than 60 minutes and more than one release of lag, with latest refusal. Unknown coverage does not create or clear lag.

## Call paths

- E1. Run the lock check before the first mutating Git operation in `rust/plangraph-cli/src/host_sync_release/rollout_preflight.rs::run` and `refresh_main.rs::refresh`. Use the existing `oversight/checks/install_current.rs::evaluate` and `compare` receipt check. Add one `release-lag` subject per reporting host, separate from the existing immediate artifact-integrity and drift signals. Include the latest failed rollout stage and refusal from the local host-sync rollout receipt or name that evidence unavailable.

## Reuse

Extend the current host-sync cycle lock, process reader and receipt/finding lifecycle. Use the receipt’s `activated_head()` for installed-release identity and `install_current.rs::main_stamp` for the pinned main head. A release step is a change in the pair `(ReleaseStamp.digest, ReleaseStamp.deploy_tree)` between adjacent commits on main’s first-parent chain. The second field covers unit-only revisions. Count those transitions from the activated head to main (stop at two for the threshold). Compare stamps and history with a bounded Git read outside the install lock. An unavailable object or off-chain installed head leaves lag unknown and preserves the existing drift check; do not estimate from raw commit count. Persist the first qualifying complete observation per host in the existing check data. Reset on observed catch-up; an unreadable observation cannot add covered time or clear an open finding. Require more than an hour of consecutive complete over-threshold observations at a five-minute lag cadence with one runner tick of allowed jitter, preserving the start across releases while the host stays behind. Schedule `install.current` every 300 seconds via `oversight/checks.toml`. Keep full artifact digest evaluation hourly. On lag-only passes set `complete` false and emit `release-lag` as a known absence only when complete lag evidence proves recovery. Add the `install.current` arm to `oversight/checks/mod.rs::known_absences` so `runner.rs` forwards that absence to the inbox. Pass an escalation period of 3600 seconds in the `install.current` inbox reading even though evaluation is due every 300 seconds. The inbox multiplies that period by 36, preserving the existing 36-hour threshold. Leave prior artifact findings unobserved between full scans. A dirty checkout or a different Git lock is still handled by its existing policy.

Add exact source mappings using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. `rust/plangraph-cli/src/host_sync_release/index_lock.rs` maps to `docs/host-tools.md`.

## Tests

- X1. E1, changed. cargo target plangraph-cli::host_sync_rollout::stale_index_lock_is_quarantined_before_install. Asserts B1's real scratch worktree, eleven minute abandoned lock and same-pass install, plus live holder, nine minute lock, unreadable process list and other-lock refusals.
- X2. E1, changed. cargo target plangraph-cli::oversight::checks::install_current::tests::release_lag_is_reported_after_one_hour_and_two_releases. Asserts B1's 61 versus 59 minutes, one-release and documentation-only commit controls, unknown history, idempotent cause and latest refusal. Through the runner and inbox, assert that a lag-only recovery clears an open `release-lag` and preserves artifact findings. Assert a persistent unacknowledged artifact finding escalates at 36 hours.

## Non-goals

Keep repository configuration drift and dirty-checkout recovery with their existing items.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Quarantine an abandoned host-sync index lock and surface a host that is over one release behind for an hour. | X1 X2 |

Run the card check command and collect the evidence after deploy on the landed revision. Require green CI and review outside every writer family.

## Open questions

None.
