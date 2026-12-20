# Restore verified Keeper snapshot pulls and alarm on stale copies

plan_source: Keeper digest for plangraph:KEEPER-SNAPSHOT-SERVE-IMPORT-BROKEN and router/DECISIONS.md rule 7.10 (D-5862)
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: 336b97090a03e91585ff64ed2424b7791b072f757d5158024c16ff4f7271216c
tree SHA-256: fe73b4474ff1a176fc020a628641c6a6cb4378117db871d708c7a545d790dc81
evidence_after_deploy: Record one successful forced-command pull and one subsequent scheduled verified refresh on the reader, plus a stale and recovery alert from the same configured check.

## Objective

Serve signed Keeper snapshots from the production checkout so the reader pull succeeds and oversight reports when the verified local copy stops refreshing.

## Decision sources

The reported failure is the forced command's Python import in a noninteractive SSH session. The checked-in command generator already renders an absolute checkout src path as PYTHONPATH with an absolute interpreter (`src/plangraph/keeper/snapshot_serve_path.py::forced_command`). Use its documented print/check flow (`docs/SNAPSHOT-SERVE-PATH.md:8`) against the active production main checkout under rule 7.10 (D-5862). Apply the resulting command to the existing restricted entry through the attended deploy owner. Record a clean-environment test as the service identity. The reader unit's PYTHONPATH applies only to the reader (`deploy/systemd/pg-snapshot-pull.service:6`).

## State and ownership

The serving side retains its configured source, format and verification (`src/plangraph/keeper/snapshot_serve.py::envelope`). The reader refreshes the local data file only after checking the response and the local high-water mark, even when the sequence stays the same (`src/plangraph/keeper/snapshot_pull.py::pull`). Health reads that file's modification time from the configured snapshot path as the refresh time. Use the explicit reader config path already bound by the service and the same snapshot path resolution rules as the reader. Absent file, unreadable file, or a future time produces an unhealthy reason. More than three five-minute pull intervals without a verified publication is stale. Read the body metadata and report the sequence beside the age when readable. Keep alert state in the existing oversight ledger. A failed fetch leaves the last copy available and does not refresh its age.

## Call paths

The timer still invokes the reader's installed pull command. The forced command uses only its installed config and ignores client-supplied command text (`src/plangraph/keeper/snapshot_serve.py::main`). Register the Rust freshness observation for the same configured reader hosts in the operational oversight path (`rust/plangraph-cli/src/oversight/checks/operational.rs`, `rust/plangraph-cli/src/oversight/timers.toml:87`). The standalone health command returns nonzero with the same reason and emits structured age, sequence and threshold fields without config contents. Return healthy after the next good pull, including an unchanged sequence.

## Reuse

Keep the existing command renderer, restricted SSH setup, verified wire envelope and reader. Use the oversight check and delivery conventions in `rust/plangraph-cli/src/oversight/checks/mod.rs`. The repository update adds Rust health logic and tests. The incident repair itself is a configuration correction with the existing tool.

## Tests

- `forced_snapshot_pull_uses_the_production_checkout_in_a_clean_environment` runs the documented generated command with no inherited imports and a signed disposable fixture, through the reader's envelope path. Exercise a checkout path with spaces and compare the resulting sequence and signature verification. Include the incident command without the generated import path as the negative control.
- `snapshot_pull_health_alarms_on_stale_copy_and_recovers_on_same_sequence` drives the new CLI and the oversight check with an injected clock. A failed pull leaves the file stale, a successful same-sequence pull clears it, and absent and future timestamps project distinct unhealthy reasons. On the base there is no age observation.

## Non-goals

A serving protocol change, a replacement signer, host provisioning and modifying reader fallback authority are outside this repair.

## Acceptance

Run the card checks. Confirm the installed forced command passes the documented path check and that the real reader unit exits zero. Record a verified sequence and a subsequent scheduled refresh with healthy age. Rehearse stale and recovery observation using the disposable fixture.
