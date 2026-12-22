# ITEMS-CLOSE-BY-THEMSELVES-AFTER-HOST-SYNC

- plan_source. pipeline-plan-1112 supplied item contract and D-7457. Source identity SHA-256 2d30e82555d3854cde03a877cff60069ae8104fce6dab229e30e016f1033d08e.
- base commit. b1c4eeed2d161168bef9beb39fb09daee0485c49
- card SHA-256. e54e1a349f6f305ca2fcd6b7abb864dda65dab9c1de3102ed79cb99017f6c894
- tree SHA-256. 4ad94663a468aea414203a61fc3ba9a827254e0a1fe6d5b8296e2b69aa479551
- evidence_after_deploy. Capture healthy release reads and bound Live witnesses, plus the ordinary scheduled deployments reaching Keeper without a session.

## Objective

Make normal host-sync activations and recurring Live readbacks drive the Keeper's transition from done to deployed without a session.

## Decision sources

D-7457 supersedes this item's D-7275 merge-close timing and its earlier requirement to keep a Live item open. KEEPER-STATE-DEPLOYED owns the authorized named merge-to-done path in PR 1. KEEPER-STATE-DEPLOYED-SETTLEMENT owns host reconciliation, historical evidence evaluation, incident/reopen and the oversight beat in PR 2. Commit `39a6f783f` reused verified native receipt coverage on frozen close. Commit `8eab97fca` checked the Keeper interpreter and native startup. Commits `52455d0cf` and `911d97469` installed and verified role-scoped units during release. Commit `7cfc961e8` supplied the Keeper landing registry through protected deployment. None of those commits establishes correlated recurring Live witnesses after close. Preserve the earlier reviewed host-local probe design from `d16a5c1d1` with deployment replacing its close gate and sidecar watch replacing its proposed second cursor.

## State and ownership

Use `Cycle::finish_cycle` at `rust/plangraph-cli/src/host_sync_release/rollout.rs:70` after a successful activation and healthy current readback. The installed host-sync process owns a host-local activation identity and atomically published witness snapshot under its normal release directory. Preserve the ID on healthy no-op ticks. Invalidate the previous binding when activation begins; use a new one on install, verified adoption or rollback. Bind host ID, repository, activated revision, artifact identity, activation ID, item key, exact Live clause digest, protected local template digest, observation time and result. If release validation fails, publish no current binding.

The operator installs `host-sync-live-probes.json` in the existing protected host-sync configuration directory. Its top level is an array of reviewed static templates. Each template has `key`, `clause_sha256`, `command`, `expected_line` and optional `timeout_secs`. Require unique canonical item keys in the configured repository project and a lower-case digest of the item's exact UTF-8 done criteria. The command is nonempty argv with an absolute executable as the first element. Only the explicitly reviewed local argv is allowed. Invoke it directly without adding a shell or interpolating Keeper, forge or readback values. Reject an empty or multiline expected line. Use the existing 1–300 second timeout bounds, further limited by the remaining tick budget.

Under the rollout lock, write version 1 `live-probe-bindings.json` in the host release state directory. Fields are `version`, `repo`, `host`, `activated_revision`, `activation_id`, `release_digest` and `entries`. The repository and host are canonical registry identities, and release digest identifies the verified artifacts. Sort entries by key. Changes invalidate the affected template digests without changing a healthy ongoing activation. Write version 1 `live-probe-results.json` with the same binding fields except `results` replaces `entries`. An entry has `key`, `clause_sha256`, `template_sha256`, `observed_at_ms`, `outcome`, `command` and `matching_line`. Hash the canonical validated template for the template digest. Observation time is unsigned UTC epoch milliseconds. Store the latest observation per key and current binding. The outcomes are `passed`, `failed` and `unavailable`. Only a pass includes the validated argv and exact matching line. Leave both fields null on a non-pass. Read back only when the common binding fields and per-entry template and clause digests agree before and after execution and on the remote read. Keeper checks current identity, landing and clause, rejects a future timestamp or one older than 24 hours, and orders observations by timestamp within the binding.

Use one 60-second budget per host tick and cap captured stdout at 64 KiB. Run on first activation and on normal ticks for missing or failed observations, or a pass at least 12 hours old. Order by least recent attempt and then key. A pass requires a zero exit status, valid UTF-8 and exactly one line equal to the expected line after removing only its LF or CRLF terminator. A completed nonzero exit or a valid, in-budget output mismatch is failed. A timeout, failed spawn, oversized or unreadable output, or unbound data is unavailable. These results leave a verified release active. Use `pg_worker_core::redact::redact` on each argument, their combined argv representation, and the expected line before execution or publication. Refuse any template that needs redaction and do not emit its values in diagnostics. Check the matching line with the same redactor before publication, and withhold the result as unavailable if it needs redaction. Validate the same safety rule on authenticated readback before persisting evidence. Discard every other output line and do not publish failed output or raw stderr. The host needs no Keeper write credential.

## Call paths

- E1. Host-sync install/adoption, then authenticated artifact-only release readback through `rust/plangraph-cli/src/host_sync_release/readback.rs:28`. Extend the artifact-only reply with an optional `live_probe` object containing `bindings` and `results` in the file shapes above. Omit only that field if snapshots and current release disagree, preserving verified installation. Fleet collection through `rust/plangraph-cli/src/host_sync_release/fleet.rs:52` validates host, repository and revision, and adds the data to the bounded existing observation passed to KEEPER-STATE-DEPLOYED. Older reporting hosts supply no correlated Live witness until upgraded.
- E2. Keeper receipt input through `rust/plangraph-cli/src/keeper_policy/refresh_preview/release.rs:20`. Warm it outside the write lock once per generation. Compare observations against all required hosts, current binding, item-owned pinned landings and exact clause. A verified installed descendant and an equal revision both cover the landing. No host-behind partial activation may mark an item deployed. Idempotent rereads preserve the same witness identity. Publish a newer verified failure with its normalized unit, enrolled host and activation when there is a unit binding. Keeper records a single incident for that unit, host and activation across affected items and preserves already deployed state unless installed ancestry is lost or a settlement hold is withdrawn. Host-sync never closes an item or reopens it directly.

## Reuse

Use `rust/plangraph-cli/src/keeper_policy/refresh_preview/release.rs:189` for receipt identity, the fleet host registry and existing fixed remote readback command. In `rust/worker-core/src/live_probe.rs:78`, extract a shared bounded executor for spawn, process cleanup, deadline and output capture. Add a public bound-probe entry point returning the three typed outcomes to the host-sync crate. Keep the legacy `run` adapter at `rust/worker-core/src/live_probe.rs:68` with its exact full-output comparison and existing bool journal shape. The legacy binary remains a read-only caller. Reuse the public redactor at `rust/worker-core/src/redact.rs:73`. PR 1 preserves old evidence and marks historical rows deploy unknown. Only PR 2 evaluates historical proof and makes automatic settlement writes after the authorized named pass and release of the scheduled hold.

## Tests

- X1. E1, changed. cargo target host_sync_live_probes::activation_binding_changes_and_publishes_only_current_witnesses. Asserts B1's healthy and rollback cycles, due scheduling, template and wire validation, argv and matched-line refusal before publication, partial/unavailable readback and safe passive retries.
- X2. E2, changed. cargo target keeper_host_sync_evidence::live_readback_is_bound_to_the_exact_release_and_clause. Asserts B2's current witness, host behind, old clause, timeout, repeat receipt and newer failure, including positive ancestry for a newer installed revision.
- X3. E1, changed. cargo target live_probe::bound_probe_distinguishes_failures_and_preserves_legacy_matching. Asserts B1's exact one-line match including CRLF, nonzero exit, oversized output, timeout and preserved legacy whole-output matching.

| Check | Test file | Marker |
| --- | --- | --- |
| X1 | `rust/plangraph-cli/tests/host_sync_live_probes.rs` | changed check, new Rust test |
| X2 | `rust/plangraph-cli/tests/keeper_host_sync_evidence.rs` | changed check, new Rust test |
| X3 | `rust/worker-core/tests/live_probe.rs` | changed check, new Rust test |

## Non-goals

The governing item owns state transitions and the debt list. This item publishes host facts. It does not grant an install outside the existing host registry/manifest or require a session to watch the rollout.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Healthy activations publish a verified binding and only safe witnesses. The shared executor preserves legacy behavior and distinguishes failure and unavailability. | X1 X3 |
| B2 | E2 | Current witnesses reach Keeper without a session and duplicate receipt input is idempotent. | X2 |
| I1 | E1 E2 | Backlog and new items use the same scheduled production reconciliation. | judged: registered hosts must provide actual receipts / a known merged item progresses after all required hosts report and the old known pending backlog is measured / host and Keeper evidence plus elapsed merge-to-done and done-to-deployed |
