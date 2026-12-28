# KEEPER-HOST-INSTALLS-READY-BUILT-PROGRAMS

- plan_source. SHA-256 9eedf6912ca558db7da2c7ae73210bf37f05255cadc9ee8e6c8779a3dbe878c9 of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. 8b7f75c66d3769dfd9731ac3ee0eb57010c5cd88cbee73a129c4db1295213c57
- tree SHA-256. aba6ecf71504f640df7867fca667b938219e191599a09a59237c4eb4587ad418
- evidence_after_deploy. On an authorized Keeper-host release record no Cargo or rustc process during install and an available-memory drop of at most 500 MB from the preinstall level.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Install compatible prebuilt releases on the Keeper host without invoking Cargo or rustc.

Serves. WISH-PIPELINE-RUNS-BY-ITSELF.

Chain. The canary publishes verified artifacts. The Keeper host stages and activates them.

Takes in. Pinned commit, builder artifact receipt and receiver platform.

Gives. A verified activation or one refusal finding.

Replaces. Compiling a release on the receiving host.

## Decision sources

Source summary. December 25 owner order on coordinator memory. Use build = receive on the Keeper host.

Add a `build` profile enum with `receive` and the existing local default in `rust/worker-core/src/host_profile.rs::HostProfile`. For `receive`, select the configured canary using the fleet registry and request the complete candidate set for the pinned commit. Check manifest identity, the configured host target triple, compatible C library family and minimum version, release stamp, binary inventory, and each recorded SHA-256. Reject duplicate, absolute, traversing, symlink or unexpected members and never fetch a fallback revision. Read platform compatibility from runtime/config metadata without starting a compiler.

## State and ownership

The builder owns its private staged bundle and publishes the keyed manifest atomically after verification. The receiver owns a private staged copy. Validate before publication or unit changes, then activate via the existing candidate transaction. Discard failed staging, keep the running release and emit one finding keyed by host and candidate, with the first refusal named. The site profile is an operator-owned rollout setting. This clone has no `deploy/fleet/hosts.json`; document the registry setting and use the existing example profile for a fixture.

## Call paths

- E1. Branch on build mode in both `rust/plangraph-cli/src/host_sync_release.rs` install and `host_sync_release/rollout_handoff.rs::publish_release` and `stage_build`. Extend `rollout_artifacts.rs::BuildRelease` and the bounded manifest/receipt transport in `fleet.rs::read`.

## Reuse

Reuse `build.rs::with_artifacts` on the builder and `build.rs::verify_artifacts` and the existing receipt and rollback path on the receiver. Extend `rollout_handoff_protocol.rs` if the staged candidate needs more metadata.

## Tests

- X1. E1, changed. cargo target plangraph-cli::host_sync_rollout::receive_activation_installs_verified_bundle_without_cargo. Asserts B1's valid package through the release path with fake cargo and rustc as traps.
- X2. E1, changed. cargo target plangraph-cli::host_sync_rollout::receive_activation_refuses_bad_bundle_before_publication. Asserts B1's missing and mismatched head, triple, newer library, modified binary and malformed bundle, one finding and unchanged installed release.

## Non-goals

HOST-CODE-SYNC and HOST-SYNC-ACTIVATION-STARTS-NO-BUILD retain their sequencing and build placement policies.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Install compatible prebuilt releases on the Keeper host without invoking Cargo or rustc. | X1 X2 |

Run the card check command and collect the evidence after deploy on the landed revision. Require green CI and review outside every writer family.

## Open questions

None.
