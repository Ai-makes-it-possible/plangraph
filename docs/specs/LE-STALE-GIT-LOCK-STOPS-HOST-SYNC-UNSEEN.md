# LE-STALE-GIT-LOCK-STOPS-HOST-SYNC-UNSEEN

- plan_source. SHA-256 4eaf87f9425c26a29d1c0db92a443f780e8a82d870195e70eb700820d8496265 of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. 57919e2a1c9fb3f3b6e0a60dde677f7432b74a650e71fd168a5696c39005e95b
- tree SHA-256. b2bd405774126271d1b1324d597a634e539b6430cf06fc9fdcdeaae3c4e757c5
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

Record original path, age and preserved destination in the existing rollout log and receipt. Continue normal sync in the same pass. Determine release lag by ordered verified release receipts available for that host, with main and installed identifiers. Keep first seen across runs with recorded coverage. Emit one current finding per host only after strictly more than 60 minutes and more than one release of lag, with latest refusal. Unknown coverage does not create or clear lag.

## Call paths

- E1. Run the lock check before the first mutating Git operation in `rust/plangraph-cli/src/host_sync_release/rollout_preflight.rs::run` and `refresh_main.rs::refresh`. Read host receipts through `fleet.rs::read` and report via existing `oversight/release.rs::release_observation` and inbox registry.

## Reuse

Extend the current host-sync cycle lock, process reader and receipt/finding lifecycle. Use `host_sync_release/readback.rs::current_readback` for installed-release identity. A dirty checkout or a different Git lock is still handled by its existing policy.

Add exact source mappings using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. `rust/plangraph-cli/src/host_sync_release/index_lock.rs` maps to `docs/host-tools.md`.

## Tests

- X1. E1, changed. cargo target plangraph-cli::host_sync_rollout::stale_index_lock_is_quarantined_before_install. Asserts B1's real scratch worktree, eleven minute abandoned lock and same-pass install, plus live holder, nine minute lock, unreadable process list and other-lock refusals.
- X2. E1, changed. cargo target plangraph-cli::host_sync_rollout::release_lag_is_reported_after_one_hour_and_two_releases. Asserts B1's 61 versus 59 minutes, one-release control, idempotent cause and latest refusal.

## Non-goals

Keep repository configuration drift and dirty-checkout recovery with their existing items.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Quarantine an abandoned host-sync index lock and surface a host that is over one release behind for an hour. | X1 X2 |

Run the card check command and collect the evidence after deploy on the landed revision. Require green CI and review outside every writer family.

## Open questions

None.
