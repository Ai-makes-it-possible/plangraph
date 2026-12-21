# LE-IN-KEEPER-MERGE-REFRESH-HOLDS-THE-LOCK-AND-GROWS-THE-HEAP

Bound Keeper merge-close lock holds and measure heap growth

- plan_source. Supplied sb14-1102 item brief and the sb14f-1102 review order. Reviewed item specification SHA-256 92736373bc5f0a29789b9048859e62f16a05deb05109c439791e7a88682c8ec3.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 951dbf5dcd036698206357d306adf9a80365eb1e9e95be893bc0aca415570ad1
- tree SHA-256. f614e3badf53db6b5c0ec77cb34d99521f4ca612749076b08322b70cf8c442db
- spec format. typed-facts
- evidence_after_deploy. Attach fixture timing for watch, ordinary dry run and apply, plus the baseline allocation attribution and six-hour controller readback, with request counts, refresh generation counts and lock-wait coverage. Exercise a host-sync whoami during a refresh under its deployed timeout before changing the timer posture.

## Objective

Keep merge-close requests below two seconds of global lock hold and establish stable anonymous RSS at unchanged load.

## Decision sources

D-7356 and the incident correction distinguish the 86.7 s refresh from the hourly report's 50,187 ms write hold. The report calls `rust/plangraph-cli/src/merge_close.rs::reconcile_with`, which sends `apply=false, watch=true`. `src/plangraph/keeper/api.py::_handle` times it as a write and `src/plangraph/keeper/api_routes.py::_close_merged_auto` evaluates the dry run and updates the watcher alert. RSS declined from 4,387 MB to 3,430 MB without a restart. Attribute retained allocations or allocator residency by verb/pass before selecting a heap fix. Use comparable bursts and quiet intervals, with process identity, elapsed time, request counts, anon RSS and per-pass allocation/retention values. Report an inconclusive attribution as incomplete acceptance.

## State and ownership

Pin one complete warm generation and one committed candidate view per report. Take a short lock to pin generation identity and do shared authorization work. Scan, project, serialize and build proposals outside the global lock using a private view. Apply the existing watcher finding transition only after a complete scan and an identity/current-generation check under the lock. Preserve refusal and pagination semantics, and record receipt and snapshot effects only on paths that already own them. On failed reads, incomplete scans or changed source identities, discard speculative results and retain the last usable generation and proposal file. For an applying request, use the pinned projection as preparation only. Revalidate current evidence, item state and the generation under the existing transaction before applying bounded work. Report retry or continuation with the existing cursor contract. A refresh callback already takes its own generation lock. Maintain the established lock ordering and keep all slow I/O out of their shared publication section.

Generate one canonical docs-map fragment per source for `rust/plangraph-cli/tests/keeper_merge_lock.rs`. Each maps to `docs/keeper-operations.md`. The card glob authorizes the generated map filenames.

## Call paths

E1. Install the Rust production callback at the existing Keeper ready binding in `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/daemon.rs`. Use the already-authenticated dispatch and existing timing boundary for the unchanged HTTP verb. The binding must cover scheduled watch, ordinary dry run and apply without changing a Python source file. Keep service and CLI identity intact. E2. Measure generation build and reuse in `rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon.rs::run_pass` and isolate refresh, report, auth and apply holds in the observed traces.

- E1. Authenticated close request and scheduled report.
- E2. Refresh generation build and reuse.

## Reuse

Use `rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon.rs::control` as the established native lock-release seam, the timed scope in `src/plangraph/keeper/api.py`, and the read-only scan contract in `docs/specs/LE-KEEPER-SNAPSHOT-REBUILD-HOLDS-THE-GLOBAL-LOCK-CLIENTS-TIME-OUT.md`. That spec's refresh isolation stands. This follow-up covers the subsequent dry-run and apply dispatch. Keep the installer and timer paths as read inputs.

## Tests

- X1. E1, changed. cargo target keeper_merge_lock::paused_report_serves_whoami_and_commits_no_item. Asserts B1's result. File `rust/plangraph-cli/tests/keeper_merge_lock.rs` (new). Test new. Start the installed serve entry point against a fixture database, block proposal evaluation using a barrier, exercise actual HTTP whoami, assert no item mutation and verify one bounded watcher update after resume. Run for both existing SQLite and production Postgres fixtures. Assert total hold, including any reacquisition, is below the bound.
- X2. E2, changed. cargo target keeper_merge_lock::unchanged_merge_generation_is_reused. Asserts B2's result. File `rust/plangraph-cli/tests/keeper_merge_lock.rs` (new). Test new. Run two report requests on one generation, count scans and shared-lock scopes, then force a stale generation and confirm retry without partial proposal or apply. Predictable contention supplies the base failure.
- X3. E1, changed. cargo target keeper_merge_lock::ordinary_dry_run_stays_under_global_lock_budget. Asserts B1's result. File `rust/plangraph-cli/tests/keeper_merge_lock.rs` (new). Test new. Call the actual HTTP verb with apply=false and watch absent. Pause outside-lock work and assert a concurrent whoami completes. Time the global lock, including reacquisition, and require no item, watcher, or snapshot mutation.
- X4. E1, changed. cargo target keeper_merge_lock::apply_revalidates_state_and_bounds_global_lock_hold. Asserts B1's result. File `rust/plangraph-cli/tests/keeper_merge_lock.rs` (new). Test new. Call the actual HTTP verb with apply=true. On one run apply a verified candidate once. On a second run change its state while preparation is paused and require retry or refusal without stale close. Sum all global lock holds per request and require under 2,000 ms on both runs. Use deterministic barriers for prepare and apply.

## Non-goals

Host-sync timer enablement, a keeper restart and a schema change require separate authority. Fix selection follows the attribution result.

## Acceptance

Run the named Rust target. Across six hours at unchanged load, every close_merged_auto hold is less than 2,000 ms, close_merged_auto is the attributed holder for fewer than 1% of all requests and anonymous RSS stays within 10%. Retain raw counts and window extrema. A real host-sync whoami issued during refresh must answer within its configured timeout.

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The watch and ordinary dry run serve concurrent whoami within the budget. Applying revalidates and commits only eligible work with bounded total global lock hold. | X1 X3 X4 |
| B2 | E2 | Two unchanged requests use the same generation. A stale generation keeps the last valid result. | X2 |

## Questions

- Which attribution method is deployable? Option A (default) would capture per-process heap samples across an hourly burst and quiet period and correlate with timing rows. Option B would use per-stage allocation counters if sampling is unavailable. Reconfirm the write set after attribution if the growing owner falls outside this card.
