# HANDOFF-READY-SNAPSHOT

plan_source: Keeper digest, batch 71 snapshot slice as tracked in the batch follow-up checkpoint, and the base marker work carried by a978b45f.

base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a

card SHA-256: 4f689665f6422fd4e45d570051a5a919ca3fe96ed0b6832adf373989b88a57e9

tree SHA-256: e4a5c865b8bf8c4bf5e4fb483f4ed3ece0a549489bf954c90f7ae59f37805afa

evidence_after_deploy: Check a controlled native recycle and the rendered service template with the synthetic watchdog fixture. Record verified resume pair and late-note visibility after ready-time edits, plus refusal of an invalid pair.

## Objective

Make every ready recycle use the same hash-verified handoff and card captured at ready and show subsequent edits in the resume digest.

## Decision sources

tools/hooks/context_guard.py::cmd_ready already validates the originals, writes both snapshot files and publishes v2 hashes and paths. At base rust/pg-spawnd/src/session/restart/successor.rs::verified_handoff checks only the handoff, allowing fallback to the mutable original. restart/card.rs::newest checks both snapshots but can silently fall back to the originals or require them to be readable first. The deployed external watchdog is still the router tool named by deploy/ctx-watchdog/ctx-watchdog.service.in. Its donor pair_problem/ready_handoff and late-notes conventions are the compatibility reference.

## State and ownership

Treat a ready v2 marker containing either snapshot field as a commitment to the whole pair. Require both canonical paths and both hashes and choose them atomically as one input. Missing, corrupt or partial snapshots refuse and leave the predecessor active, even if the original still matches. Older v2 markers without snapshot fields may use the original pair only when both hashes match. Preserve unversioned pre-ready boot and manual resume behavior outside marker-driven recycle. Revalidate at the start under the existing role lock and before the launch consumes the inputs, and carry the marker identity into the successor command. A changed original becomes supplemental text, including changes to the card. Resolve the original marker `handoff` against `cwd`. Derive `<handoff stem>.late-notes.md` next to that original, using the original handoff's `file_stem` (the basename without its final extension). For `handoff-a.md` plus `handoff-a.card.md`, the only sidecar is `handoff-a.late-notes.md`. Its first line is `ready_marker_sha256: <lowercase SHA-256 of the exact ready marker bytes>`, followed by a blank line and the bounded Markdown notes. The digest hashes the same bytes it parsed and displays notes only when that field matches. Write the sidecar atomically and delete an old sidecar when the matching marker produces no notes. Missing originals still permit a verified snapshot pair and produce a coverage note when edits cannot be read. Never mutate the snapshots in the consumer. Use bounded reads, same-directory resolution and existing work-root constraints.

## Call paths

Use the same Rust pair verifier in the direct ready successor, restart's newest-card path and the watchdog-facing `pg-spawnd session-lifecycle ready-verify --marker FILE --json` entry. Register `ready-verify` in restart/cli.rs under the dispatch already wired in rust/pg-spawnd/src/main.rs:184. Return `handoff`, `card`, `ready_marker_sha256` and optional `late_notes` in one JSON object on success. Return a nonzero status before launch on an invalid pair. Keep the guard producer's already-shipped v2 format and kick path. In deploy/ctx-watchdog/ctx-watchdog.service.in export `PLANGRAPH_READY_VERIFY_BIN` with the installed absolute pg-spawnd path. Specify the contract for a watchdog adapter to append `session-lifecycle ready-verify --marker FILE --json`, require success, and consume the returned pair and marker hash before launch. Preserve existing turn-ended, role-stopped and retry decisions in the template fixture. The installed `ExecStart` points outside this checkout, so use a synthetic watchdog subprocess that loads the rendered template and follows that contract for the in-repo acceptance test. Pass the verified card and handoff to the native resume digest explicitly with the marker. Read the corresponding bounded sidecar in rust/plangraph-cli/src/site/resume.rs and report supplemental late notes separately from the readiness evidence. Digest re-verifies the pair on read.

## Reuse

Keep pg-spawnd's role lock, scope and live-session checks, the guard's v2 marker and the existing ready fixture producer. Use the same stem convention as the donor watchdog and consume its established sidecar name. Use the repo's existing atomic private write and hash readers.

## Tests

- session::restart::snapshot_pair_blocks_launch_on_tamper_or_partial_marker drives the ready successor and restart-card paths, corrupts only the card and asserts zero launches and no stop. Valid snapshots still work with both originals unavailable.
- fleet_launch_parity::restart::watchdog_recycle_shares_pair_and_late_notes drives watchdog-compatible invocation with late edits in both originals. Assert it resumes from fixed bytes and the native digest prints only the matching sidecar.
- handoff_ready_fixture::ready_snapshot_pair_replays_through_native_digest uses the existing producer with a good and bad pair. Verify legacy hashed originals, cross-generation sidecar rejection, and retry after simulated sidecar write failure.

## Non-goals

The handoff-check installation and external watchdog source/edit and rollout are outside this write set. The native direct successor, service-template interface and synthetic parity test are the release boundaries of this spec.

## Acceptance

Run the card command against the native direct successor and the rendered service template with its synthetic watchdog. Check that one successor consumes the verified pair and can read each late note. An invalid snapshot must prevent a restart even with matching originals. The external consumer's activation remains a separate rollout action.
