# ITEMS-CLOSE-BY-THEMSELVES-AFTER-HOST-SYNC

- plan_source. pipeline-plan-1112 supplied item contract and D-7457. Source identity SHA-256 2d30e82555d3854cde03a877cff60069ae8104fce6dab229e30e016f1033d08e.
- base commit. b1c4eeed2d161168bef9beb39fb09daee0485c49
- card SHA-256. 19503054ec5da70ceb545715fb03e18eb5223053fbc0a6ac1ed419b8a86f5907
- tree SHA-256. 7b661c5367a2245d12f64bd3e8a197cb48760cdb5c6c2b211d4ad6c5c7e51b3f
- evidence_after_deploy. Capture healthy release reads and bound Live witnesses, plus the ordinary scheduled deployments reaching Keeper without a session.

## Objective

Make normal host-sync activations and recurring Live readbacks drive the Keeper's transition from done to deployed without a session.

## Decision sources

D-7457 supersedes this item's D-7275 merge-close timing and its earlier requirement to keep a Live item open. KEEPER-STATE-DEPLOYED owns the authorized named merge-to-done path in PR 1. KEEPER-STATE-DEPLOYED-SETTLEMENT owns host reconciliation, historical evidence evaluation, incident/reopen and the oversight beat in PR 2. Commit `39a6f783f` reused verified native receipt coverage on frozen close. Commit `8eab97fca` checked the Keeper interpreter and native startup. Commits `52455d0cf` and `911d97469` installed and verified role-scoped units during release. Commit `7cfc961e8` supplied the Keeper landing registry through protected deployment. None of those commits establishes correlated recurring Live witnesses after close. Preserve the earlier reviewed host-local probe design from `d16a5c1d1` with deployment replacing its close gate and sidecar watch replacing its proposed second cursor.

## State and ownership

Use `Cycle::finish_cycle` at `rust/plangraph-cli/src/host_sync_release/rollout.rs:70` after a successful activation and healthy current readback. The installed host-sync process owns a host-local activation identity and atomically published witness snapshot under its normal release directory. Preserve the ID on healthy no-op ticks. Invalidate the previous binding when activation begins; use a new one on install, verified adoption or rollback. Bind host ID, repository, activated revision, artifact identity, activation ID, item key, exact Live clause digest, protected local template digest, observation time and result. If release validation fails, publish no current binding.

Each probe comes from explicit reviewed operator-installed local configuration. Validate the template's canonical item, repository scope, allowed executable argv and single-line expected result. Never execute a Keeper note, forge value or request body. Reuse bounded local Live execution, a per-tick 60-second budget, 64 KiB captured output limit, bounded per-probe timeout and stable order by least recent attempt and item key. Run on first activation and at subsequent normal ticks for missing/failed observations or passes at least 12 hours old. The freshness bound is 24 hours. Store only the validated command and matched single line for successful proof. Categorize a completed exit/output mismatch as failed and unreadable data, timeout or unbound old observations as unavailable. Neither rolls back an otherwise healthy release. Host never needs a Keeper write credential and the ordinary local daily probe retains its own legacy journal.

## Call paths

- E1. Host-sync install/adoption, then authenticated artifact-only release readback through `rust/plangraph-cli/src/host_sync_release/readback.rs:28`. Extend the readback with an optional bound snapshot. Omit only that field if snapshots and current release disagree, preserving verified installation. Fleet collection through `rust/plangraph-cli/src/host_sync_release/fleet.rs:52` validates host, repository and revision, and adds the data to the bounded existing observation passed to KEEPER-STATE-DEPLOYED. Older reporting hosts supply no correlated Live witness until upgraded.
- E2. Keeper receipt input through `rust/plangraph-cli/src/keeper_policy/refresh_preview/release.rs:20`. Warm it outside the write lock once per generation. Compare observations against all required hosts, current binding, item-owned pinned landings and exact clause. A verified installed descendant and an equal revision both cover the landing. No host-behind partial activation may mark an item deployed. Idempotent rereads preserve the same witness identity. Publish a newer verified failure with its normalized unit, enrolled host and activation when there is a unit binding. Keeper records a single incident for that unit, host and activation across affected items and preserves already deployed state unless installed ancestry is lost or a settlement hold is withdrawn. Host-sync never closes an item or reopens it directly.

## Reuse

Use `rust/plangraph-cli/src/keeper_policy/refresh_preview/release.rs:189` for receipt identity, the fleet host registry and existing fixed remote readback command. Reuse `rust/worker-core/src/live_probe.rs` from the native host-sync crate, factoring a bounded line matcher if needed without changing the legacy full-output check. PR 1 preserves old evidence and marks historical rows deploy unknown. Only PR 2 evaluates historical proof and makes automatic settlement writes after the authorized named pass and release of the scheduled hold.

## Tests

- X1. E1, changed. cargo target host_sync_live_probes::activation_binding_changes_and_publishes_only_current_witnesses. Asserts B1's healthy and rollback cycles, due scheduling, input validation, partial/unavailable readback and safe passive retries.
- X2. E2, changed. cargo target keeper_host_sync_evidence::live_readback_is_bound_to_the_exact_release_and_clause. Asserts B2's current witness, host behind, old clause, timeout, repeat receipt and newer failure, including positive ancestry for a newer installed revision.

| Check | Test file | Marker |
| --- | --- | --- |
| X1 | `rust/plangraph-cli/tests/host_sync_live_probes.rs` | changed check, new Rust test |
| X2 | `rust/plangraph-cli/tests/keeper_host_sync_evidence.rs` | changed check, new Rust test |

## Non-goals

The governing item owns state transitions and the debt list. This item publishes host facts. It does not grant an install outside the existing host registry/manifest or require a session to watch the rollout.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Healthy host activation and no-op ticks publish the expected verified binding, with safe revalidation on rollback. | X1 |
| B2 | E2 | Current witnesses reach Keeper without a session and duplicate receipt input is idempotent. | X2 |
| I1 | E1 E2 | Backlog and new items use the same scheduled production reconciliation. | judged: registered hosts must provide actual receipts / a known merged item progresses after all required hosts report and the old known pending backlog is measured / host and Keeper evidence plus elapsed merge-to-done and done-to-deployed |
