# FULL-CI-ONLY-AFTER-EVERY-EARLIER-RED-PASSES-ON-THE-HEAD

plan_source: Keeper digest, prior-CI replay already on main, and D-7266 landing policy.

base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a

card SHA-256: 3fc40f637bef564b179dc581365511d8e9062e8e8bc35a86aed35c0cdfd9e2e1

tree SHA-256: a6ef4fd7dc086040d44db55dffc1b78cfa0a5fd215fd91883a6c450749a4c415

evidence_after_deploy: In a controlled PR replay, reproduce two historical independent Reds, verify exact-head replay receipts and prove that a changed head returns to blocked until it qualifies.

## Objective

Require each unresolved earlier failed check to pass on the candidate head before a new full Tests run or merge-queue entry.

## Decision sources

D-7266 and AGENTS.md:47 put PR branches and the merge queue on the current landing path. Keep prior CI on that path. rust/plangraph-cli/src/land/prior_ci.rs::latest currently returns at the first substantive red attempt or a later success, so a second red run can hide a different earlier failure. Read the same repository and branch using exact workflow, run, attempt and head identity, stable job identity including matrix dimensions, and the failed test selectors or pinned Windows step from prior_ci/replay.rs. A rerun success settles earlier obligations only for jobs whose complete rerun results prove the failed selectors executed successfully. A genuine complete green Tests run closes all observed obligations up to that baseline, with trusted job coverage. A successful job on a later otherwise-red run does not close an earlier exact-head replay obligation for a future candidate.

## State and ownership

Extend the private common-Git receipt in prior_ci.rs::inputs, keyed by repository, branch and full candidate SHA. Version the receipt and bind it to the ordered source run/attempt/job IDs, normalized check descriptors and successful execution results. Determine the complete unresolved set since the most recent complete green baseline. Preserve every distinct source and deduplicate execution only when platform, selector and pinned step are equal. Unsupported jobs, failed enumeration, inconsistent pagination or unreadable logs leave a visible blocker. A dependency-only CI gate may be skipped under the existing verified downstream-failure rule. Never clear old evidence with a cancellation or a green rerun lacking coverage. Recheck history after replay and before publish or queue entry. A moved head, newly observed failure, old receipt format or failed check requires a new pass. Write atomically after all checks succeed.

## Call paths

Use the current replay CLI in land/cli.rs and require calls in land/mod.rs, chain.rs, beta_push.rs and tick_forge.rs. Add a managed land-train enqueue --repo DIR --pr NUMBER --head SHA entry in land/cli.rs through land/tick_forge.rs. Resolve the current PR repo, branch and full head and require the receipt before the queue mutation. Use a forge operation conditional on the expected head, then check the enqueue response. If the forge cannot guard the operation by head, refuse it. Install this entry in the operator landing path. Require the actual PR head at queue admission. The subsequent forge-generated merge-group head follows its existing full CI gate. Preserve the current native Windows runner and pinned source-workflow mapping in prior_ci/replay.rs. Legacy Python tests may execute as historical replay targets. For suspected flakes, direct the operator to the same-run failed-job rerun, then recompute obligations from forge evidence.

## Reuse

Extend prior_ci.rs::attempt_jobs and its checked pagination, existing repository/head validation, isolated Checkout and atomic receipt writer. Reuse replay.rs::named, windows_job, route_windows and execute. Keep one collector for gate and replay.

## Tests

- prior_ci_tests::independent_red_attempts_require_the_union drives require/record with one Linux selector on the older failure and a disjoint Windows requirement on the newer failure. A receipt for either alone refuses. Cancelled/interrupted attempts never establish a green baseline.
- prior_ci_tests::partial_rerun_settles_only_proved_jobs exercises same-run rerun success and a surviving older selector, then invalidates the passing receipt by changing candidate SHA or source attempt. Preserve native Windows failure behavior.
- prior_ci_tests::unreplayable_historical_job_blocks_after_later_red verifies a named failure with unavailable logs cannot silently disappear and that a complete green workflow baseline closes covered history.

- prior_ci_tests::enqueue_refuses_moved_head_and_does_not_mutate_forge drives the public enqueue path against a fake forge and proves both stale receipts and a race between proof and the queue mutation leave the PR unqueued.

## Non-goals

Unmanaged external pushes, introducing new Python tests, and restarting shared integration branches are outside this item.

## Acceptance

Run the card command. The two-failure fixture must prove refusal before push/queue, a pass after both selectors or jobs succeed on one pinned head, and refusal after changing either the candidate or unresolved history.
