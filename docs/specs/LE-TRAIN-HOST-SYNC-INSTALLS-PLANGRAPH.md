# LE-TRAIN-HOST-SYNC-INSTALLS-PLANGRAPH

plan_source: PLAN-pipeline-2026-12-17.v1.1.md §3.6 C4, §7 and MAP2-plan-to-keeper.md
base commit: main at 9b942c361cfe597f91bce5c4d73be8ab06c5d430
card SHA-256: 299391115bd03e4ca108bb14532a07274ed3a992fa4fab6a49be1d5c26dbda18
tree SHA-256: 05b9ec543529e5259a634c5fecd85a3bdc60af9b110fff03a9d11db56cfcc79f
evidence_after_deploy: per-host installed digest readback and rollout outcome summary

## Objective

Require byte-level readback of plangraph and its pg-spawnd companion against the intended host build before a rollout succeeds.

## Decision sources

- Accepted plan §3.6 C4 and §7. MAP2 §1–3 reopens the existing controller item and folds in the installed pg-spawnd probe. Attended priorities rank 14 reports a controller CLI missing `review --gate`, a symptom rather than a digest comparison. Plan reviews r1–r3 require stale-digest failure.
- Start on main. Reuse the bundled fallback from `43b4c90ad` on pushed alpha. Cherry-pick the relevant `land/deploy_host.rs::RealSys::run` and fixture changes for this capability where they are missing. Preserve existing disk hygiene coverage and avoid pulling its unrelated behavior into this item.
- The release plan comes from Cargo host-binary metadata through `host_sync_plan.rs`. `host_sync_release.rs::install_with` currently records SHA-256 calculated while copying each artifact. `readback` and `verify_installed` read the destination under the release lock but accept the receipt's binary membership. `rollout.rs::Cycle::activate` reads back before health yet writes a SHA-only per-host success receipt. `land/deploy_host_check.rs::check_binary` checks prerequisites and path shape, not bytes.

## State and ownership

The host installer hashes the two required build artifacts after successful build, under the existing exclusive release-install lock and before publication. Compare the digest returned by each copy with its independently measured source digest and persist those intended digests in the existing schema 2 ReleaseReceipt with build and activated identities. Reject omission, blank digest, wrong architecture/path choice, destination symlink or mismatch for either required binary even when the remaining receipt verifies. `readback` checks the resolved installation directory with the shared lock and must compare the runtime executable path that the configured rollout uses, including a bundled invocation. Platforms use their own artifact digests.

Add a versioned digest proof beside the existing per-host SHA-only success marker. It holds host ID, activated head, build head, release identity and expected/observed digests for both binaries. Preserve the existing marker format so an installed older CLI can still follow an updated canary. The upgraded reader requires both files for the exact revision and host. The rollout owner publishes the proof atomically under existing local/fleet locks after verification and health, then publishes the legacy success marker as the commit indicator. A local old marker triggers fresh readback and health before it is upgraded. Interrupted or failed activation invalidates both files through the existing rollback journal, and a proof alone is ignored. On retry validate actual bytes even when checkout SHA is current. Preserve existing restart, restore and release-hold policy.

## Call paths

Drive timer and direct `plangraph host-sync run CONFIG` through `Cycle::run` and `Cycle::activate`, and the cached-receipt fast path through the same digest verification. Direct install and `--refresh-main` use the existing installer/readback, and `--check-release` and fleet `--release-receipts` use the same validated format. For landed deployment of a binary through `land-train deploy-host`, after install call the exact-head, bundled `--check-release` path and require verified destination evidence before success. Keep `rollout_health.rs::binary_health` smoke checks for the installed CLI and `pg-spawnd health --json` as execution checks in addition to hashing. Per-host absence or mismatch remains visible to the fleet caller and cannot be reported as a successful rollout.

## Reuse

Use `deploy_manifest/stamp.rs::ReleaseReceipt`, its existing SHA helper, `host_sync_release.rs::publish/readback`, `land/deploy_host.rs::parse_release_receipt`, and the existing installer, lock, controller host selection and rollback journal. Preserve the existing `--check-release` JSON fields for fleet/keeper consumers. The per-host rollout receipt is the only durable addition.

## Tests

- `rollout_refuses_stale_plangraph_before_success_receipt` drives `host-sync run` with a successful copy command that leaves a previous CLI after install. Check refusal, rollback, no new success receipt, and success under a correct install.
- `rollout_rejects_receipt_missing_required_cli_and_spawnd` drives the same command with syntactically valid but incomplete, stale and correct digest receipts. It also checks that a legacy follower can read the original marker from an updated canary and an updated follower requires the matching proof. Retain `receipt_with_a_replaced_binary_is_repaired` and assert verified digests after repair.
- `landed_binary_deploy_refuses_stale_cli_readback` drives the deploy-host binary action with independently supplied artifacts, installed paths and exact-head receipt; assert old plain, missing, wrong and correct digests, including bundled fallback. Update existing rollout receipt fixture comparisons to structured receipts.

## Non-goals

Global binary equality across platforms, service health as a substitute for byte comparison and a new release installer are outside scope.

## Acceptance

Run the card's two fixture suites. The deployment owner then runs the existing landed rollout on the configured hosts and supplies the per-host receipt and check-release results in a bundle directory. Attach only coverage counts, sanitized binary names, digest-match outcomes and refusals. An unreachable or stale host stays unverified.

## Write set

The card and tree name the complete implementation write set, including mapped documentation and tests. The card's check command is the local mechanical acceptance.

Ship with: none (release-install and deployment validation have their own production entry points)
