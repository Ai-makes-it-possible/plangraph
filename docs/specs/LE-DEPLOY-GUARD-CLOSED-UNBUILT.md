# LE-DEPLOY-GUARD-CLOSED-UNBUILT

plan_source: Keeper digest, D-6790, D-6792, D-6797, D-7014 and current router rules 3.124 (D-7133) and 9.23. The queue admission procedure is in skills/attended-implementer/references/operating-model.md:173–195.

base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a

card SHA-256: 24479f994ea80a97047de0d04c94f610469ec9871397c3988b98894227fb15eb

tree SHA-256: c2c59c9b51830458d24e8a50e7fbdba67a81285abeb0ccbad760458a87d9a924

evidence_after_deploy: Attach installed unit and binary readbacks for each applicable host, a refused over-age queue preflight, the same debt count in the orchestrator digest and daily line, and a Keeper close refusal followed by a verified close.

## Objective

Make deployment inventory, overdue debt and verified live proof visible and enforceable through current landing and close entry points.

## Decision sources

- D-7133 rule 3.124 replaces per-PR GO rows. Current operation gives the attended session GitHub queue admission (`skills/attended-implementer/references/operating-model.md:173–195`). Run the deployment gate at that authorization point. Preserve the existing guard caller at `tools/merge_batch_land.py:675` for compatibility.
- Main already has the unit/timer/binary inventory with host roles, env and first-run definitions (`deploy/manifest.toml`, `deploy_manifest/mod.rs:54–79,141–153`), coverage and install support, status sampling and stamp logic (`deploy_manifest/report.rs::sample`), and the guard with dated exceptions (`deploy_manifest/guard.rs::check`). Keep these authorities. The guard distinguishes fresh deployment debt and unverifiable coverage, and its refresh classifies this invocation's results before writing cache (`land/deploy_guard.rs::run_with`).
- D-6790/D-6797 in rule 9.23 govern evidence and install. Existing `src/plangraph/keeper/evidence_types.py:192–202` requires live proof for an explicit Live clause and applies the existing reasoned no-deploy rule to the eligible remainder. Use `store_close.py::_deploy_pending` and verify actual close doors before declaring a rollout complete.

## State and ownership

The manifest at the deployed base and configured registry determine required entries per host. The host owner installs via host-sync, samples systemd and binary stamps, and publishes the existing pinned ledger. Carry earliest known pending age across valid refreshes. A missing host or unverifiable age stays unknown and refuses admission. Reuse committed exceptions scoped to affected entry/host and bounded by expiry. The attended controller admits only on a successful new preflight bound to the exact candidate SHA and current protected base SHA. Any base/head change invalidates the receipt and causes a new preflight. An offline or declined read yields no receipt. The gate itself performs reads and never queues.

## Call paths

Keep the existing guard CLI and text behavior. The attended procedure invokes `plangraph land-train queue-admit --repo DIR --pr N --head HEAD --base BASE --apply` with the independently reviewed PR number for an independent change and the aggregate train PR number for a train. Use the exact reviewed PR head and protected base in both cases. For a train, the aggregate PR is the sole queue candidate. Omit `--apply` for a read-only check.

In `rust/plangraph-cli/src/land/cli.rs`, resolve the open PR's node ID, head and protected base using `ci_watch/github.rs::Gh` for readback. Require the hosted SHAs to match the supplied values, refresh the deployed-base guard, and bind the deployment pins and observation time to them. On apply, recheck the hosted head and base immediately before calling a landing-local `enqueue_pull_request(pull_request_id, expected_head_oid)` adapter in `land/cli.rs`. Use one `gh api graphql` request to `enqueuePullRequest` with `EnqueuePullRequestInput.pullRequestId` set to the resolved node ID and `expectedHeadOid` set to the reviewed head. Require a returned `mergeQueueEntry.id` before reporting admission. A failed refresh, overdue unexcepted entry, changed ref or API error is a refusal. Retries run a fresh preflight. Host-sync and manifest coverage retain their existing responsibilities. [GitHub queue admission](https://docs.github.com/en/graphql/reference/pulls#enqueuepullrequest)

Feed the shared fleet summary from `deploy_manifest/report.rs::fleet_count` into both resume and the daily watchdog digest. Propagate unavailable coverage explicitly and retain the same per-host diagnosis path through deploy-status. Exercise ordinary close and merged close against the deployed server using the same verified row rules, including current epoch and required host coverage. Historical closed items stay outside the mutation scope. Report their installed state through the manifest.

## Reuse

Reuse `deploy_manifest::Manifest::coverage`, the existing host-sync install planner, `deploy_manifest::ledger::Ledger`, the guard exception parser and `watchers.rs:240`'s digest caller. Use the Keeper verifier and close code as read-only dependencies under D-7207.

## Tests

- `queue_deploy_preflight_binds_base_head_and_refuses_overdue_debt` drives queue admission using a recording GitHub transport. Exercise an independent PR and an aggregate train PR. Verify one `enqueuePullRequest` request with the selected PR node ID and pinned head per successful apply. Check zero mutations for a read-only invocation, overdue debt, unreachable host, outdated binary, changed candidate/base and expired exception. Include a valid-exception case and an API refusal without an admission receipt.
- `deployment_debt_is_shared_by_status_digest_and_daily_line` drives the public status and resume paths and asserts matching counts and explicit missing host coverage.
- Regression lock covered by the card check. `live_clause_refuses_close_on_merge_alone` drives real Keeper HTTP fixture doors with missing, unverified, old-epoch, incomplete-host and verified proof. The refusal is already expected at the base through `src/plangraph/keeper/store_review.py::_require_live_evidence`. A no-deploy declaration alone cannot satisfy an explicit Live clause.
- Keep manifest coverage and first-run tests green. During rollout use host-sync check and status against every enrolled host.

## Non-goals

Per-PR GO rows, duplicate deployment manifests, ad hoc installs and backlog reopening are outside this item.

## Acceptance

Run the card checks and the live readbacks. The installed status identifies per-host debt, the queue preflight reports refusal before admission, and close records a verified production result for the canary.

Integrate the resume-digest changes with the child, friction and Keeper identity additions so each planned source is displayed once.
