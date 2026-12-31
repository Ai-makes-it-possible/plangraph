# KEEPER-HOST-INSTALLS-READY-BUILT-PROGRAMS

- plan_source. SHA-256 9eedf6912ca558db7da2c7ae73210bf37f05255cadc9ee8e6c8779a3dbe878c9 of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. cb67df09bc8a31895aeb714fb532e5baa90b79c22983d5d2a99517d60603ea2e
- tree SHA-256. e3240e7626cbdf43431b2240ab0364949b62e2d88f6014e252a5d7ea4118dab5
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

Add a `build` profile enum with `receive` and the existing local default in `rust/worker-core/src/host_profile.rs::HostProfile`. For `receive`, select the configured canary from `rollout_config.rs`, resolving its transport through the fleet registry and request the complete candidate set for the pinned commit. Check manifest identity, the configured host target triple, compatible C library family and minimum version, release stamp, binary inventory, and each recorded SHA-256. Reject duplicate, absolute, traversing, symlink or unexpected members and never fetch a fallback revision. Read platform compatibility from runtime/config metadata without starting a compiler.

## State and ownership

The configured rollout canary is the sole producer. Before candidate activation it builds with `Candidate::stage` and publishes the union of Keeper binaries and required Claude hook binaries, keyed by candidate head, target triple and Keeper profile, in a private `release-bundles` directory under the existing host-sync state. Publish by renaming a completed sibling staging directory after validating the manifest and members. Reuse the retained bundle on a second request for the same key. The receiver pulls it over `host_command::ssh` using the canary registry route in `fleet.rs`, invoking the installed `plangraph host-sync --serve-release-bundle` with full commit, triple and profile selectors. Serve only complete retained bundles by validated key. Stream a length-prefixed JSON manifest followed by the exact declared byte counts in manifest order into private receiver staging. Cap the manifest at 1 MiB, the stream at 1 GiB and the transfer at 120 seconds; reject trailing bytes and unavailable or unreadable results. Validate before publication or unit changes, then activate via the existing candidate transaction. Discard failed staging, keep the running release and emit one finding keyed by host and candidate, with the first refusal named. The site profile is an operator-owned rollout setting. This clone has no `deploy/fleet/hosts.json`; document the registry setting and use the existing example profile for a fixture.

## Call paths

- E1. Branch on build mode in both `rust/plangraph-cli/src/host_sync_release.rs` install and `host_sync_release/rollout_handoff.rs::publish_release` and `stage_build`. Call publication from the canary branch of the ordinary rollout as well as explicit release staging. Add producer publication and the read-only service in `host_sync_release/release_bundle.rs`, dispatch it in `host_sync.rs::run_cli`, and add the bounded binary fetch next to `fleet.rs::read`. Extend `rollout_artifacts.rs::BuildRelease` and the receipt protocol. Both `rollout_handoff.rs::Candidate::stage` and `claude_hooks.rs::install` must require complete received hook artifacts in receive mode. Their existing missing-hook Cargo fallback applies only to local build mode.

## Reuse

Reuse `build.rs::with_artifacts` on the builder and `build.rs::verify_artifacts` and the existing receipt and rollback path on the receiver. Extend `rollout_handoff_protocol.rs` if the staged candidate needs more metadata.

Register the source mapping `rust/plangraph-cli/src/host_sync_release/release_bundle.rs` to `docs/host-tools.md` in its own fragment.

Register the source mapping `rust/plangraph-cli/tests/host_sync_rollout/prebuilt_bundle.rs` to `docs/host-tools.md` in its own fragment.

## Tests

- X1. E1, changed. cargo target plangraph-cli::host_sync_rollout::receive_activation_installs_verified_bundle_without_cargo. Asserts B1's valid package through the release path with fake cargo and rustc as traps.
- X2. E1, changed. cargo target plangraph-cli::host_sync_rollout::receive_activation_refuses_bad_bundle_before_publication. Asserts B1's missing and mismatched head, triple, newer library, modified binary and malformed bundle, one finding and unchanged installed release.
- X3. E1, changed. cargo target plangraph-cli::host_sync_rollout::canary_publishes_complete_bundle_through_fleet_transport. Asserts B1's canary staging and serving through a fake SSH adapter, complete Keeper and Claude hook members, refusal of incomplete publication and reuse of a published bundle.

## Non-goals

HOST-CODE-SYNC and HOST-SYNC-ACTIVATION-STARTS-NO-BUILD retain their sequencing and build placement policies.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Install compatible prebuilt releases on the Keeper host without invoking Cargo or rustc. | X1 X2 X3 |

Run the card check command and collect the evidence after deploy on the landed revision. Require green CI and review outside every writer family.

## Open questions

None.
