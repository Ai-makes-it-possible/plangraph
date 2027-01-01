# LE-CLOSING-PASS-CLOSES-BUT-REPORTS-FAILURE-AT-ITS-TIME-LIMIT

- plan_source. Supplied item plangraph:LE-CLOSING-PASS-CLOSES-BUT-REPORTS-FAILURE-AT-ITS-TIME-LIMIT, priority 8, review tier standard. SHA-256 575eb30bef02c9f7638e4d76bab9de2673c2d9ebd9d254adcc76d7a4f3afb9bd of the Markdown from Objective through Open questions.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. 5fde506cd7e7a91346fd8af9884ab244c2e4adf8ef0bb9c317177d1486007c6a
- tree SHA-256. 5e14b8068a6a7d174716d56c26ad9e28e733f1f61d1bdf78be17a74f1483f587
- evidence_after_deploy. After authorized deployment capture ten consecutive timer passes on the Keeper host from the journal. Each must finish in under 180 seconds without timeout, with stage timings and any closed keys. Record the deployed revision and pass IDs.

## Objective

Scheduled closing reports its stage timings, reconciles timed-out apply outcomes and skips unchanged repository scans.

## Decision sources

`merge_close/daemon.rs::run` owns the client deadline and `close_limit`. `refresh_preview/daemon.rs::run_pass` calls `pages` and `daemon_pages.rs::apply_committed`; transactions may commit before report delivery. `scope.rs::retain_ready` and `settle_applied` pin repository tips and pending work.

Fetched main 43b11372 changes daemon test support and claim binding; retain those fixture changes and use the current scheduled control endpoint.

## State and ownership

Generate a request ID in the scheduled client and persist pass/page receipts through the authenticated Keeper with that ID. In each page transaction persist the precise closed keys and results with the apply; read a terminal state plus committed pages at the pinned pass ID. Distinguish ready, partial, failed and still running. Reserve bounded read-back time inside the pass budget; if apply transport times out, query status and receipts without repeating apply. Report each committed key once, preserve pending/failed outcome, and fail if authoritative read-back cannot establish the outcome. A confirmed never-started pass keeps the existing skip behavior. Use pinned verified default tip and existing ledger/index generation to skip only unchanged history scans with reusable index; still evaluate pending work, changed Keeper eligibility, and retry outstanding duties.

## Call paths

Bracket preflight/wait, scope and fetch/refresh, pending-duty retry, planning, per-page apply, snapshot publish, cursor settle, reporting, and timeout read-back. Emit one client journal record `merge_close_timing` with version, pass_id, mode, disposition, elapsed_ms, client_ms and keeper_ms maps. Stages omitted if unreached; include `keeper_timing_unavailable` when necessary. Emit on validated invocation paths including seats refusal, busy/pending, normal success, partial and errors; malformed usage exits before emitting a pass row. Keep the normal key rendering and report authoritative recovered results through the same renderer.

- E1. Scheduled merge-close CLI and timeout recovery.
- E2. Keeper scheduled control, transaction receipts and unchanged-scan decision.

## Reuse

Reuse `SlowKeeper`, existing busy/never-started classification, `scope.rs` ledger and fresh tip fences, and existing transaction paths. Do not skip deploy retry or held/pending reporting based only on Git tip.

## Tests

- X1. E1, changed. cargo target merge_close_busy::keeper_scope_never_skips_or_repeats_a_pass_that_may_have_applied. Asserts B1's observable result. Extend curl stub with committed then timed-out apply, duplicate receipts and unavailable read-back. Assert one apply, one printed line each, authoritative exit and journal timing. Preserve malformed-request and never-started controls.
- X2. E2, changed. cargo target plangraph_cli::keeper_policy::refresh_preview::daemon::scheduled_tests::scheduled_pass_closes_merged_items_and_records_the_deployment_as_a_duty. Asserts B2's observable result. Extend scheduled_tests/fixture.rs to drive actual `control` with scheduled:true, mandatory disposable PostgreSQL, and native refresh dependencies, rather than fake Pass::preview/apply. Assert server stages including duty retry/pages and exact transactional receipts, unchanged tip scan skip and pending duty retry.

Use the card command in the implementation checkout. Record the selected test count, red on the base, and green on the implementation. Offline fixtures use synthetic inputs.

## Non-goals

A timed-out apply is never replayed as a recovery attempt. Manual full scans retain their explicit behavior.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A timed-out committed pass reports each closed item once, exits according to read-back, and fails if read-back is unavailable. | X1 |
| B2 | E2 | Timed stages expose the budget, and unchanged history skips scanning while pending work remains eligible. | X2 |

## Dispatch prerequisites

- Held at dispatch false

## Open questions

None.
