# KEEPER-TIMERS-WAIT-FOR-RESTART-REFRESH

- plan_source — Keeper item digest supplied for this batch, D-7263 and D-7269 in the router decision ledger.
- base commit — `e75569ca3`.
- card SHA-256 — `7705a9eeef367d7f4343d7d9609e2bdc1a41d3dea7156a880508d1e2343f6527`.
- tree SHA-256 — `62387f01a9db44f29a2474a023247a53e6112a7db27e40ab810a5608951af688`.
- evidence_after_deploy — From an authorized Keeper restart, retain both timer invocation IDs, exit statuses and refresh dispositions, then capture the next successful close and reconciler passes.

## Objective

Keep both scheduled merge jobs healthy across a confirmed Keeper restart refresh, and resume normal processing when the index is ready.

## Decision sources

D-7263 shipped polling and backoff for the then-current timer path. D-7269 records that installed code and the running daemon can differ after deployment. The deployed close unit now calls `merge-close --keeper-scope` (`deploy/systemd/pg-merge-close.service:14`), whose handler treats any non-ready reply as failure (`rust/plangraph-cli/src/merge_close/daemon.rs::run`). Reconcile still starts the legacy refresh control and can fail on the first transport error (`rust/plangraph-cli/src/merge_close.rs::reconcile_with`, `rust/plangraph-cli/src/merge_close/refresh.rs::refresh_index`).

- A successful authenticated scan response of `running`, a structured `merge_index_running` refusal, or loss of contact after such a response is positive refresh evidence. If a scheduled run starts while the endpoint is unavailable, retry the initial connect or timeout within the read-only refresh wait. Treat the expired wait as a skip only if the endpoint then confirms a running generation or a restart is established by the service's invocation changing on the Keeper host. Read the unit invocation before the first request and again on transport failure via the local user service manager. A missing unit, unreadable invocation or persistent endpoint outage with no positive evidence remains an error.
- A reached Keeper reporting `failed`, bad configuration, malformed data, authorization refusal, and a transport failure in the apply or proposal phase are failures. Release readiness means a completed fresh scan, with its existing budget and diagnostics. Expose a stable pending outcome with a reason and waited seconds. Preserve the existing `refresh_pending` journal tag and add `disposition=skipped-refresh` to both deployed jobs.

## State and ownership

Keep retry state in memory inside one timer invocation. Reuse the existing capped backoff and bound the initial transport attempts by the same absolute refresh deadline. After a confirmed restart, resume when status reports idle, then skip if the remaining wait expires. A skip leaves the native cursor, item evidence and last complete proposal untouched. After a lost apply response, do not resubmit apply in that invocation. The timer's existing next tick and durable close cursor reconcile committed pages. See `rust/plangraph-cli/src/merge_close_unit.rs::run_unit`, `rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon.rs::run_pass`, and the two timer definitions in `deploy/systemd/`.

## Call paths

- Have `merge_close::daemon::run` share the scheduled preflight with `merge_close::reconcile`. The unit passes `merge-close --keeper-scope --scheduled`. Use authenticated status for scoped preflight. It can wait on an existing generation but does not start a second scan before the server performs its scoped refresh. Reconcile continues to use start/status/resume. The native server returns a typed pending response only before entering a close page. After close begins, return the existing pass result or failure. Explicit full rebuilds and read-only one-off diagnostics keep their existing error contract.
- In the reconciler, preserve `reconcile_with`'s complete-report validation and atomic proposal write. Share the restart handling with the legacy scheduled close, keeping its continuation and pending streak semantics. Use existing authenticated refresh control and transport. All new logic and tests are Rust.

## Reuse

Use `refresh::refresh_index`, `ScheduleTiming`, `SlowKeeper` and the bounded request implementation in `rust/plangraph-cli/src/feeder/adapters.rs`. Keep the existing per-project recovery and close/disposition reporting.

## Tests

- `deployed_timers_defer_a_confirmed_restart_then_resume` drives the binary with the deployed units' arguments against a Rust scripted transport fixture. Cover connection loss, replacement Keeper idle, running at the deadline, next-tick success and a preserved seeded proposal. Assert one skipped-refresh record per deferred invocation, exit zero, and zero close pages or proposal writes on the deferred pass. The base scoped client exits 1 for a running reply.
- `deployed_timers_keep_real_failures_visible` uses the same fixture for no restart signal, denied request, failed scan and an ambiguous apply response. Assert nonzero exit, no retry of apply, and no replacement of a prior proposal. The base supplies no native distinction for a pre-page pending outcome paired with these failures.

## Non-goals

Keep cadence, deployment, review policy, landing eligibility and the durable cursor format in their existing owners. Start no new service.

## Acceptance

Run the card's `check_cmd`. After deployment, confirm both systemd invocations report success while their refresh is pending, then follow the scheduled ticks to a completed close and a replacement reconcile proposal. A failed scan must remain distinguishable in the journal.
