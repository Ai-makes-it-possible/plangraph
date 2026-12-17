# PIPELINE-ROLLOUT-BINARY-DIGEST-READBACK

plan_source: PLAN-pipeline-2026-12-17.v1.1.md §3.6 C4, §7 and MAP2-plan-to-keeper.md
base commit: green main containing the bootstrap and host-profile predecessor, or their dependency-closed pushed head per D-7251. Repository inspection pinned to 9b942c361cfe597f91bce5c4d73be8ab06c5d430
card SHA-256: 1d728ed5126988f5aceeae981c470b92df76985fbf53d236379ce04d55c20880
tree SHA-256: 8f17a2ebd3a12fb5bcf23e4a28734706208ebd759d9bcf3541a4b0fc50a038d0
evidence_after_deploy: per-host installed digest readback and rollout outcome summary

## Objective

Require byte-level readback of plangraph and its pg-spawnd companion against the intended host build before a rollout succeeds.

## Decision sources

- Accepted plan §3.6 C4 and §7. The dispatch batch at `keeper-batch-rest.v1.yaml:306–323` creates PIPELINE-ROLLOUT-BINARY-DIGEST-READBACK, correcting LE-TRAIN-HOST-SYNC-INSTALLS-PLANGRAPH. Before dispatch, point the new item's `design_ref` to this reviewed file and select the new card and changelog key. `src/plangraph/keeper/item_fields.py:48–53` permits a repository-relative reference to the reviewed filename.
- Use the same host-profile base as C2, including release integration from `a1b6f8d8c:rust/plangraph-cli/src/host_sync_release/rollout.rs:129`. Reuse the bundled fallback from `43b4c90ad` on pushed alpha. Apply the relevant `land/deploy_host.rs::RealSys::run` and fixture changes where absent, preserving disk hygiene coverage.
- The release plan comes from Cargo host-binary metadata through `host_sync_plan.rs`. `host_sync_release.rs::install_with` currently records SHA-256 calculated while copying each artifact. `readback` and `verify_installed` read the destination under the release lock but accept the receipt's binary membership. `rollout.rs::Cycle::activate` reads back before health yet writes a SHA-only per-host success receipt. `land/deploy_host_check.rs::check_binary` checks prerequisites and path shape, not bytes.

## State and ownership

The host installer hashes the two required build artifacts after successful build, under the existing exclusive release-install lock and before publication. Compare the digest returned by each copy with its independently measured source digest and persist those intended digests in the existing schema 2 ReleaseReceipt with build and activated identities. Reject omission, blank digest, wrong architecture/path choice, destination symlink or mismatch for either required binary even when the remaining receipt verifies. `readback` checks the resolved installation directory with the shared lock and must compare the runtime executable path that the configured rollout uses, including a bundled invocation. Platforms use their own artifact digests.

The host rollout writes a version 1 sibling proof with host ID, activated head, build head, release identity, explicit Boolean `with_keeper_backup`, a unique journal transaction ID, and expected/observed digests for both binaries. Copy the mode from the same parsed rollout config that selects install and readback (`rust/plangraph-cli/src/host_sync_release/rollout.rs:43–44,244–248,261`). Keep the SHA-only success marker format for existing canary readers. A new transaction under the existing local and shared locks journals the exact local marker and proof paths, mode and transaction ID before invalidating the old marker and proof. Extend `rollout_restore.rs::Snapshot` to retain that intent across crashes. Remove the old marker durably before any activation or proof replacement. After fresh byte readback and health, atomically publish the new proof and then the SHA marker, making the marker write the commit point.

Recovery at `rollout.rs:283–294` finishes the journal only when the marker and valid proof agree with the pending host, revision, backup mode and transaction ID. An old same-SHA pair, a lone proof or a missing marker trigger rollback. Rollback invalidates both local success files, restores checkout/binaries/units through the existing journal and keeps the journal if restore fails. Never resurrect an old marker after failure. The cached-receipt path verifies the complete pair and actual bytes again under the currently configured mode. Existing canary ordering, restart, restore and release holds still apply.

Before collecting a rollout result, the rollout operator supplies the intended full activated revision and version 1 JSON roster of unique canonical host IDs selected from the existing HostRegistry. Each roster entry includes a required Boolean `with_keeper_backup` from that host's intended rollout config, and the intended platform-specific digest pair exported by its pre-copy installer or retained verified build receipt for an identical-tree activation in the same mode. The roster is fixed independently of replies and proofs. Refuse an empty roster, unregistered or missing-repo targets, omitted or null reply, identity, revision or backup-mode mismatch, an absent required binary and unequal expected/observed digests.

## Call paths

Use the existing timer, direct `host-sync run CONFIG`, install, refresh and check-release paths. The rollout coordinator calls `host-sync --release-receipts REGISTRY --require-head REV --roster FILE --rollout-state DIR`. DIR is the shared rollout directory resolved by the existing rollout config, the owner of the SHA marker and sibling proof. Extend `fleet.rs::run` to use the same bounded shared-state rollout lock as `Cycle::run`, and request exact-REV readback through each existing local, SSH or WSL command path. Append `--with-keeper-backup` exactly when the corresponding roster entry is true. The flag selects the distinct stamp via `host_sync_release.rs:62–67,360–369,388–395`. Include the selected Boolean additively in the check-release JSON. Require mode agreement across the roster, committed proof and reply before comparing revision and fresh bytes with the roster and both proof digests. Strict fleet readback has no fallback to the other stamp or to a reply without a mode. Lock contention leaves the coordination result pending. The diagnostic invocation at `fleet.rs:13–32,88–110` retains its existing schema, nullable rows and exit behavior. Keep the rollout health checks for the installed CLI and `pg-spawnd health --json`.

For `land-train deploy-host`, request exact-head `--check-release` using the existing bundled fallback and require byte-verified evidence for both binaries as well as the requested deployable binary. Keep the existing install/read mode selected by `Step::release_flag` from the requested binary's Cargo metadata (`rust/plangraph-cli/src/land/deploy_host.rs:143–159,199–205,252–262`). The current schema 1 wire reply carries `head`, `activated_head` and `build_head` (`host_sync_release.rs:376–384`). Compare the requested revision with explicit activation when present in either supported schema. A legacy schema 1 reply may fall back to its build identity only if it equals the requested head and any declared checkout head. For schema 2 require explicit activation. Validate build identity and exact release inputs separately. Identical-tree reuse may keep an older build head (`host_sync_release.rs:160–176`).

## Reuse

Use `deploy_manifest/stamp.rs::ReleaseReceipt`, its SHA helper, `host_sync_release.rs::publish/readback`, `land/deploy_host.rs::parse_release_receipt`, and the existing installer, lock, controller host selection and rollback journal. Preserve the existing `--check-release` JSON fields for fleet/Keeper consumers.

## Tests

- `rollout_refuses_stale_plangraph_before_success_receipt` drives `host-sync run` with a successful copy command that leaves a previous CLI after install. Check refusal, rollback, no new success receipt, and success under a correct install.
- `rollout_rejects_receipt_missing_required_cli_and_spawnd` drives the same command with syntactically valid but incomplete, stale and correct digest receipts. It also checks that a legacy follower can read the original marker from an updated canary and an updated follower requires the matching proof. Retain `receipt_with_a_replaced_binary_is_repaired` and assert verified digests after repair.
- `fleet_rollout_requires_every_target_and_both_binaries` drives the strict fleet check with matching target rows and then an omitted target, null result, one-binary reply, wrong revision and stale installed controller. Assert nonzero in strict mode, diagnostic reporting in existing collection, and success after restoring the expected artifact.
- `fleet_rollout_reads_the_roster_selected_backup_stamp` drives the fleet check and both `--check-release` forms with a mixed-mode roster and independently seeded ordinary and Keeper-backup stamps. Assert the exact flag on local, SSH and WSL requests. With the opposite stamp still valid, corrupt each selected stamp in turn and require refusal. Reject absent mode and disagreement in roster, proof or reply even when both digest pairs are identical. In the rollout fixture, retry the same revision under a changed backup mode and require a freshly committed proof for the new mode.
- `rollout_same_sha_retry_recovers_at_marker_commit_point` drives the rollout fixture with an old same-SHA marker and isolated crashes before invalidation, after proof publication but before marker publication, and after the marker write. Require rollback in the first two cases, retained success in the last, and a fresh verified retry. Update existing receipt and recovery fixture expectations.
- `landed_binary_deploy_refuses_stale_cli_readback` drives the deploy-host binary action with independently supplied artifacts and installed paths, including bundled fallback. Require success for an older identical-tree build activated at the exact requested head and refusal for the same bytes with stale activation.
- Update `deploy_sequence_reads_receipt_schema_1_and_2` and `release_receipt_requires_head_when_expected` in `rust/plangraph-cli/src/land/deploy_evidence_tests.rs:33,91`. Pass verified two-binary controls through the deploy-host read, and refuse both prior plangraph-only payloads.

## Non-goals

Global binary equality across platforms, service health as a substitute for byte comparison and a new release installer are outside scope.

## Acceptance

Run the C4 rollout, fleet and deploy-host tests in the card. The deployment owner supplies the roster, per-host proof and check-release results in an explicit bundle directory, then runs the strict fleet check for that revision. Attach coverage counts, digest-match outcomes and refusals. In the joint PR C2 owns the edits to `.docs-map` and `docs/host-tools.md`, including C4's new fleet proof contract.

## Write set

The card and tree name the complete implementation write set, including mapped documentation and tests. The card's check command is the local mechanical acceptance.

Ship with: LE-PREPUSH-GREEN-CI-RED-FIXTURE-ENV
