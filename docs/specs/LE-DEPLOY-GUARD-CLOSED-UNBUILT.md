# LE-DEPLOY-GUARD-CLOSED-UNBUILT

- plan_source. pipeline-plan-1112 supplied item contract and D-7457. Source identity SHA-256 122d50f56c3aea314bc589f50c11964268fac258434a7763e39656a0ebd6bd4b.
- base commit. b1c4eeed2d161168bef9beb39fb09daee0485c49
- card SHA-256. 277baf46eb38e2c760ba26041b1774326e3e862a45f683f52ef46508ad6a6f7c
- tree SHA-256. c5b3e626d8302246f1efe399f3af721de1f32e3162685fa513c4682cc7d1f1bd
- evidence_after_deploy. Capture current per-host inventory, exact queue preview and shared digest output for the authorized deployment.

## Objective

Keep host deployment inventory and the operator's age-based deployment guard effective after merge completion and production deployment separate.

## Decision sources

D-7457 supersedes the merge-close Live veto in this item's earlier D-6790, D-6792, D-6797 and D-7014 contract and spec. KEEPER-STATE-DEPLOYED introduces per-item debt in PR 1, and KEEPER-STATE-DEPLOYED-SETTLEMENT owns live-evidence gating of deployed and oversight beat line 3 in PR 2. Manifest inventory and the status/age/exception evaluator already ship in main through `85f224c51`. Commits `52455d0cf` and `911d97469` install role-scoped units and verify their activation. Preserve that inventory, CI coverage, host-sync install and deployed-run proof. The remaining gap is using the existing authoritative guard in attended merge queue admission and sharing the same measured inventory debt in the resume and daily digests.

## State and ownership

The persisted fleet ledger is scoped by protected manifest, host roles and observation pins. It carries first pending time across valid samples. Overdue means more than 24 hours of known debt. Missing or unverifiable fleet coverage refuses admission with its own cause. A dated exception must cover the named entry and host. The attended controller owns queue admission. Bind the successful preflight to the proposed PR, independently reviewed head, protected base and fresh deployment observations. A base/head change or unreadable fleet causes re-evaluation without a mutation. Item state alone never supplies inventory evidence. Keep decision hold receipts and dated queue exceptions distinct.

## Call paths

- E1. Connect the existing `rust/plangraph-cli/src/land/deploy_guard.rs:14` guard to the attended queue entry described in `skills/attended-implementer/references/operating-model.md`. Add `plangraph land-train queue-admit --repo DIR --pr N --head HEAD --base BASE`, with explicit `--apply` for the attended actor. Use the configured GitHub adapter and pinned node/revision readbacks. Reuse the existing guard to preflight, recheck the candidate and base before enqueue, bind the enqueue operation to the reviewed head and require the returned queue entry. Keep `tools/merge_batch_land.py` read-only and its old compatibility caller intact. Exercise independent PR, aggregate train PR and refusal in the same admission control.
- E2. `rust/plangraph-cli/src/deploy_manifest/report.rs:218` supplies fleet debt to `rust/plangraph-cli/src/watchers.rs:240` and the resume digest. Use the existing manifest comparison for status and both digests, including explicit unavailable coverage. The governing item supplies the separate Keeper item debt view. The two governing packets cover the authorized merge-to-done path without live proof and later settlement once proof arrives. An inventory health failure can hold the queue under this guard while items already deployed retain their state. Preserve the manifest coverage test for undeclared units/binaries.

## Reuse

Use the existing manifest coverage at `rust/plangraph-cli/src/deploy_manifest/mod.rs:321`, existing `rust/plangraph-cli/src/deploy_manifest/guard.rs:93` dated-exception guard, existing CI coverage, and the current manifest-driven host-sync. Do not add an independent inventory source. A successful admission reports `QUEUED` and writes no landing timeline row: recording queue admission there is outside this item.

## Tests

- X1. E1, changed. cargo target deploy_guard_core::queue_admission_binds_head_and_overdue_deployment. Asserts B1's fresh apply, dry-run, previous release, overdue unit/binary, expired exception, wrong head/base and unavailable host.
- X2. E2, changed. cargo target site_resume_cli::inventory_debt_agrees_with_status_and_daily_digest. Asserts B2's one inventory projection, matching per-host debt and explicit absent coverage.

| Check | Test file | Marker |
| --- | --- | --- |
| X1 | `rust/plangraph-cli/tests/deploy_guard_core.rs` | changed check, new Rust test |
| X2 | `rust/plangraph-cli/tests/site_resume_cli.rs` | changed check, new Rust test |

## Non-goals

The existing inventory guard is not a merge-close veto. No changes to deployed evidence authority, host rollout tooling, manifest coverage semantics or GitHub workflows.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Queue admission refuses overdue or unverified inventory and accepts a valid dated exception or passing revision. | X1 |
| B2 | E2 | Status, resume and daily digest use the same fleet debt input. | X2 |
| I1 | E1 E2 | All enrolled hosts report status and named outstanding entries or dated exceptions. | judged: live hosts provide the coverage / no unexplained debt and the preflight reflects the same pinned readings / deployment status and queue preview |

## Questions

- Q1. Should the attended gate call a single native command that can enqueue, or keep queue writes in its existing operator procedure following a protected native preflight receipt? Default is the native command already planned in the reviewed spec because it can bind the enqueue to the same reviewed candidate. Keep operator authority over apply in both choices.
