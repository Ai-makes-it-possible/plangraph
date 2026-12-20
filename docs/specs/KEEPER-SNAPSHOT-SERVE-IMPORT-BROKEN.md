# Restore verified Keeper snapshot pulls and alarm on stale copies

plan_source: Keeper digest for plangraph:KEEPER-SNAPSHOT-SERVE-IMPORT-BROKEN and router/DECISIONS.md rule 7.10 (D-5862)
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: cdbf92d148b78bde4a3c09af87a3a945ede6e7c471cb7979882142efbcfb5321
tree SHA-256: f457c735dbbedaaedefaae1af656388219b0af6b9abbdd733251fa75a56871a2
evidence_after_deploy: Record one successful forced-command pull and one subsequent scheduled verified refresh on the reader, plus a stale and recovery alert from the same configured check.

## Objective

Serve signed Keeper snapshots from the production checkout so the reader pull succeeds and oversight reports when the verified local copy stops refreshing.

## Decision sources

The reported failure is the forced command's Python import in a noninteractive SSH session. The checked-in command generator already renders an absolute checkout src path as PYTHONPATH with an absolute interpreter (`src/plangraph/keeper/snapshot_serve_path.py::forced_command`). Use its documented print/check flow (`docs/SNAPSHOT-SERVE-PATH.md:8`) against the active production main checkout under rule 7.10 (D-5862). Apply the resulting command to the existing restricted entry through the attended deploy owner. Record a clean-environment test as the service identity. The reader unit's PYTHONPATH applies only to the reader (`deploy/systemd/pg-snapshot-pull.service:7`).

## State and ownership

The serving side retains its configured source, format and verification (`src/plangraph/keeper/snapshot_serve.py::envelope`). The reader refreshes the local data file only after checking the response and the local high-water mark, even when the sequence stays the same (`src/plangraph/keeper/snapshot_pull.py::pull`). Health reads that file's modification time from the configured snapshot path as the refresh time. Use the explicit reader config path already bound by the service and the same snapshot path resolution rules as the reader. Absent file, unreadable file, or a future time produces an unhealthy reason. More than three five-minute pull intervals without a verified publication is stale. Read the body metadata and report the sequence beside the age when readable. Keep alert state in the existing oversight ledger. A failed fetch leaves the last copy available and does not refresh its age.

## Call paths

The existing timer invokes the reader's pull command. The forced command uses its installed config and ignores client-supplied command text (`src/plangraph/keeper/snapshot_serve.py::main`). The standalone Rust health command takes `--config FILE`, emits structured age, sequence and threshold fields and exits nonzero when unhealthy.

Register `snapshot.pull-stale` in `rust/plangraph-cli/src/oversight/checks/mod.rs::CHECK_IDS` and its dispatch to `checks/operational.rs`. In `rust/plangraph-cli/src/oversight/checks.toml` set algorithm `threshold`, period 300 seconds, limit 900 seconds, hosts `["all"]`, dedup `snapshot.pull-stale:<host>`, recipients `["overseer"]` and clear_after 1. Apply the evaluator only where the user snapshot pull service is installed. A known missing unit is outside the check's scope. Failure to query the user manager yields evaluation failure. A disabled timer on an enrolled reader still gets the freshness check.

Resolve the reader config from the effective user snapshot-pull service's explicit `PG_CONFIG` environment setting, via the same read-only systemd boundary used for timer checks, and expand the path as the service user. Use `<service user home>/.config/plangraph/reader.json` when the installed service has no explicit setting. A custom config must be set in the snapshot-pull service's unit environment. Missing or unreadable config on that host produces the named unhealthy result. The oversight service's own environment is irrelevant.

Review r1 muse: rejected, a timer registration already exists at `rust/plangraph-cli/src/oversight/timers.toml:87` with a 300-second period and both timer checks. The freshness evaluator uses its own checks.toml row. `oversight/config.rs::Config::parse` refuses a duplicate timer or a timer row carrying a third check id.

## Reuse

Keep the existing command renderer, restricted SSH setup, verified wire envelope and reader. Use the oversight check and delivery conventions in `rust/plangraph-cli/src/oversight/checks/mod.rs`. The repository update adds Rust health logic and tests. The incident repair itself is a configuration correction with the existing tool.

## Tests

- Base-passing rehearsal `forced_snapshot_pull_uses_the_production_checkout_in_a_clean_environment` runs the documented generated command through the reader's envelope path with a signed disposable fixture and an empty inherited import environment. Exercise a checkout path with spaces and compare the resulting verified sequence. The broken incident command without the generated import path is the negative control.
- Fail-on-base `snapshot_pull_health_alarms_on_stale_copy_and_recovers_on_same_sequence` drives the new CLI and the registered oversight check with an injected clock. A failed pull leaves a stale copy. A verified same-sequence refresh clears it. Absent and future timestamps project distinct reasons. Include enrolled and unenrolled hosts, service config override and the home-relative default in this fixture.
- The existing `oversight/config.rs::checks_toml_matches_registry` protects registry/manifest agreement.

## Non-goals

A serving protocol change, a replacement signer, host provisioning and modifying reader fallback authority are outside this repair.

## Acceptance

Run the card checks. Confirm the installed forced command passes the documented path check and that the real reader unit exits zero. Record a verified sequence and a subsequent scheduled refresh with healthy age. Rehearse stale and recovery observation using the disposable fixture.
