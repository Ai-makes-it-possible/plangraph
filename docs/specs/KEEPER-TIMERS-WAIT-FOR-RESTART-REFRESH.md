# KEEPER-TIMERS-WAIT-FOR-RESTART-REFRESH

- plan_source — Keeper item digest supplied for this batch, D-7263 and D-7269 in the router decision ledger.
- base commit — `e75569ca3`.
- card SHA-256 — `0683a5bc874720ff9c22e3c374db01599d5723491344ba077c227831fb7be299`.
- tree SHA-256 — `6a20cb5c42df109b602961ca237111e5690b459fd9f8d5e1b7991bdf1ab1c3ca`.
- evidence_after_deploy — From an authorized Keeper restart, retain both timer invocation IDs, exit statuses and refresh dispositions, then capture the next successful close and reconciler passes.

## Objective

Keep both scheduled merge jobs healthy across a confirmed Keeper restart refresh, and resume normal processing when the index is ready.

## Decision sources

D-7263 shipped polling and backoff for the then-current timer path. D-7269 records that installed code and the running daemon can differ after deployment. The deployed close unit now calls `merge-close --keeper-scope` (`deploy/systemd/pg-merge-close.service:14`), whose handler treats any non-ready reply as failure (`rust/plangraph-cli/src/merge_close/daemon.rs::run`). Reconcile still starts the legacy refresh control and can fail on the first transport error (`rust/plangraph-cli/src/merge_close.rs::reconcile_with`, `rust/plangraph-cli/src/merge_close/refresh.rs::refresh_index`).

- An authenticated `scan: "running"` with a valid generation, the existing structured `merge_index_running` refusal on a refresh control request, or transport loss after such a response is positive refresh evidence. If the initial endpoint is unavailable, retry connect failures and timeouts within the read-only wait. A different valid invocation ID also attests a restart. Read it before the first request and again on transport failure via `HostSystemctl::show(Scope::User, "plangraph-keeper.service")` and `Properties::get("InvocationID")` in `rust/plangraph-cli/src/deploy_manifest/systemd.rs`. This reads the local user manager with `systemctl --user show -p` for the existing property set, including `LoadState` and `InvocationID`. Accept only a loaded unit and a nonzero 32-digit hexadecimal ID. An absent manager, missing unit, invalid invocation or unchanged ID supplies no restart evidence. A persistent outage without positive evidence is a failure.
- A reached Keeper reporting `failed`, bad configuration, malformed data, authorization refusal, and a transport failure in the apply or proposal phase are failures. Release readiness means a completed fresh scan, with its existing budget and diagnostics. Expose a stable pending outcome with a reason and waited seconds. Preserve the existing `refresh_pending` journal tag and add `disposition=skipped-refresh` to both deployed jobs.

## State and ownership

Keep retry state in memory inside one timer invocation. The scoped preflight default is `SCHEDULED_REFRESH_WAIT` (150 seconds). The reconciler keeps `REFRESH_TIMEOUT` (95 seconds). Both use `merge_close.rs::refresh_wait` and its existing `PG_MERGE_CLOSE_REFRESH_WAIT_SECS` override. Bound transport and backoff by the remaining preflight time and the existing scoped `PASS_BUDGET` (400 seconds), measured from invocation start. Leave the existing scoped 360-second request cap in effect within the remaining pass budget. A zero wait does one immediate observation without backoff. Legacy scheduled continuation keeps its existing deadline. On expiry, a confirmed running refresh or confirmed restart returns the skip. A completed or idle status permits the appropriate scoped or reconcile path. Skips leave the native cursor, item evidence and last complete proposal untouched. A lost apply response returns failure and issues no second apply in that invocation. The next tick and durable cursor reconcile committed pages. See `rust/plangraph-cli/src/merge_close_unit.rs::run_unit` and `rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon.rs::run_pass`.

## Call paths

- Have `merge_close::daemon::run` share the scheduled preflight with `merge_close::reconcile`. The unit passes `merge-close --keeper-scope --scheduled`. Scoped preflight posts exactly `{"refresh":"status"}` to authenticated `/v1/close_merged_auto`. It only observes the background refresh and does not start one. Once status is idle or ready, issue the existing scoped apply object with `scheduled: true` added inside its `refresh` object. Reconcile keeps its existing string `start`, `status` and `resume` sequence, including resuming an idle replacement. Explicit full rebuilds and read-only one-off diagnostics keep their existing error contract.
- In `keeper_policy/refresh_preview/python/daemon.rs::control` enrich the native string status reply using the refresh object's `_generation` under the same refresh lock as its state. Return `{"scan":"idle"|"running"|"ready","generation":N}` with an unsigned integer, positive for running. Preserve failure diagnostics and add `phase:"refresh"` to `scan:"failed"`. That failure also carries the integer generation when known, null otherwise, and a scrubbed string `reason`.
- In `keeper_policy/refresh_preview/daemon.rs::run_pass`, recheck the background status as the scheduled request acquires the same refresh admission lock, before warming or entering any page. For an active conflicting background generation, return HTTP success with `{"scan":"pending","phase":"refresh","reason":"merge_index_running","generation":N,"apply_started":false}`. A failure has `scan:"failed"`, `phase:"refresh"|"apply"`, generation or null, a scrubbed string `reason` and boolean `apply_started`. Set `apply_started` before the first apply page and carry it through page and cursor failures. Completed scoped replies keep `scan:"ready"` and the existing report. The client treats only the complete typed pending tuple as a refresh skip. An apply timeout, HTTP refusal, malformed body or failed apply remains a failure even if a restart is observed afterwards.
- In the reconciler, preserve `reconcile_with`'s complete-report validation and atomic proposal write. Share the restart handling with the legacy scheduled close, keeping its continuation and pending streak semantics. Use existing authenticated refresh control and transport. All new logic and tests are Rust.

## Reuse

Use `merge_close/refresh.rs::refresh_index`, `merge_close.rs::ScheduleTiming` and `merge_close.rs::refresh_wait`. Reuse `SlowKeeper` and bounded requests in `rust/plangraph-cli/src/feeder/adapters.rs`, plus the existing `Systemctl` trait and parsed properties in `deploy_manifest/systemd.rs`. `land/deploy_host.rs::invocation_id` also reads `InvocationID`; the timer uses the full parsed response to check `LoadState` from the same observation. Keep per-project recovery and existing close dispositions.

## Tests

- `deployed_timers_defer_a_confirmed_restart_then_resume` drives the binary with the deployed units' arguments against a Rust scripted transport fixture. Set a fixture-only `PATH` to a Rust helper launched as `systemctl`; assert the exact user manager, unit and properties and return successive `LoadState=loaded` and `InvocationID=...` values. Use the same `Systemctl::show` and `Properties::parse` code as production. Cover connection loss, replacement Keeper idle, typed running and pending, next-tick success and a preserved seeded proposal. Assert the exact status verb and scoped apply object, one skipped-refresh record per deferred invocation, exit zero and zero close pages or proposal writes during the skip.
- `deployed_timers_keep_real_failures_visible` uses the same fixture for no restart signal, denied request, failed scan and an ambiguous apply response. Assert nonzero exit, no retry of apply, and no replacement of a prior proposal. The base supplies no native distinction for a pre-page pending outcome paired with these failures.

## Non-goals

Keep cadence, deployment, review policy, landing eligibility and the durable cursor format in their existing owners. Start no new service.

## Acceptance

Run the card's `check_cmd`. After deployment, confirm both systemd invocations report success while their refresh is pending, then follow the scheduled ticks to a completed close and a replacement reconcile proposal. A failed scan must remain distinguishable in the journal.
