# HANDOFF-READY-SNAPSHOT

plan_source: Keeper digest, batch 71 snapshot slice as tracked in the batch follow-up checkpoint, and the base marker work carried by a978b45f.

base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a

card SHA-256: 3cafec8378ef5bab332b6be2befeebcbdbc0a88929e64ef9be2330e84cf13885

tree SHA-256: e4a5c865b8bf8c4bf5e4fb483f4ed3ece0a549489bf954c90f7ae59f37805afa

evidence_after_deploy: Run one controlled watchdog recycle after ready-time edits and record the verified resume pair and late-note visibility. Exercise an invalid snapshot without launching a successor.

## Objective

Make every ready recycle use the same hash-verified handoff and card captured at ready and show subsequent edits in the resume digest.

## Decision sources

tools/hooks/context_guard.py::cmd_ready already validates the originals, writes both snapshot files and publishes v2 hashes and paths. At base rust/pg-spawnd/src/session/restart/successor.rs::verified_handoff checks only the handoff, allowing fallback to the mutable original. restart/card.rs::newest checks both snapshots but can silently fall back to the originals or require them to be readable first. The deployed external watchdog is still the router tool named by deploy/ctx-watchdog/ctx-watchdog.service.in. Its donor pair_problem/ready_handoff and late-notes conventions are the compatibility reference.

## State and ownership

Treat a ready v2 marker containing either snapshot field as a commitment to the whole pair. Require both canonical paths and both hashes and choose them atomically as one input. Missing, corrupt or partial snapshots refuse and leave the predecessor active, even if the original still matches. Older v2 markers without snapshot fields may use the original pair only when both hashes match. Preserve unversioned pre-ready boot and manual resume behavior outside marker-driven recycle. Revalidate at the start under the existing role lock and before the launch consumes the inputs, and carry the marker identity into the successor command. A changed original becomes supplemental text, including changes to the card. Write the existing stem.late-notes.md file atomically and bind the note to the marker identity so a previous recycle's sidecar cannot leak into the current digest. Missing originals still permit a verified snapshot pair and produce a coverage note when edits cannot be read. Never mutate the snapshots in the consumer. Use bounded reads, same-directory resolution and existing work-root constraints.

## Call paths

Use the same Rust pair verifier in the direct ready successor, restart's newest-card path and the watchdog-facing pg-spawnd session ready-verify --marker FILE entry. Keep the guard producer's already-shipped v2 format and kick path. For the external timer, route its snapshot gate and late-note generation through the native command, preserving turn-ended and role-stopped checks and the watchdog retry lifecycle. Register the full native verify command in the timer environment and expose its version in the deployment readback. The external watchdog rollout uses the command result for its pair and late-note selection before launching. Route that activation through the watchdog owner, and include its readback and synthetic timer-driven recycle as required deployment evidence. Its duplicate snapshot and late-note behavior is removed when the native call takes over, with one Python call line. The installed timer's integration check must prove it calls the verifier before any launch. Pass the verified card and handoff to the native resume digest explicitly with the marker. Read the corresponding bounded sidecar in rust/plangraph-cli/src/site/resume.rs and report supplemental late notes separately from the readiness evidence. Digest re-verifies the pair on read.

## Reuse

Keep pg-spawnd's role lock, scope and live-session checks, the guard's v2 marker and the existing ready fixture producer. Use the same stem convention as the donor watchdog and consume its established sidecar name. Use the repo's existing atomic private write and hash readers.

## Tests

- session::restart::snapshot_pair_blocks_launch_on_tamper_or_partial_marker drives the ready successor and restart-card paths, corrupts only the card and asserts zero launches and no stop. Valid snapshots still work with both originals unavailable.
- fleet_launch_parity::restart::watchdog_recycle_shares_pair_and_late_notes drives watchdog-compatible invocation with late edits in both originals. Assert it resumes from fixed bytes and the native digest prints only the matching sidecar.
- handoff_ready_fixture::ready_snapshot_pair_replays_through_native_digest uses the existing producer with a good and bad pair. Verify legacy hashed originals, cross-generation sidecar rejection, and retry after simulated sidecar write failure.

## Non-goals

The handoff-check installation and broader external-watchdog migration are separate work.

## Acceptance

Run the card command, exercise the deployed watchdog configuration, and check that one successor consumes the verified pair and can read each late note. An invalid snapshot must prevent a restart even with matching originals.
