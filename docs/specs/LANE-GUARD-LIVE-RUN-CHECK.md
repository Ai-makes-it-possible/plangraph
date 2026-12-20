# Refuse native launch when a present run cannot be read

plan_source: Keeper digest for plangraph:LANE-GUARD-LIVE-RUN-CHECK, D-6826, D-6911, D-6917 and the current shared run-ownership contract
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: 5627fa55316bc9609340bb643b6b8a8d7ec485fba33c28ed70eca8c1ed049b18
tree SHA-256: 4d56840128aa985d160fe101eb0d585959ef072d1394c3e4085aa6ee24584a23
evidence_after_deploy: After restarting the updated spawner, capture a local collision, an unreadable-run refusal and a successful check-only admission in isolated state.

## Objective

Fail closed at the destination's check-only native admission when a registered run holds a requested key or its ownership cannot be determined.

## Decision sources

The digest points to a check-only admission already present in main. Current `rust/pg-spawnd/src/lane_guard.rs::liveness` applies the shared `run_finished` contract, which keeps stopped native writers and terminal records with surviving processes as owners. Rule D-6917 and the current ownership contract take precedence over the digest's older queued-or-running shorthand. Only a trusted boolean remote-receipt marker denotes a non-owning receipt. Use the shared item-key grammar and existing typed member precedence from `rust/worker-core/src/run/record.rs::valid_item_key` and `lane_guard.rs::record_keys`.

The remaining ambiguity is `lane_guard.rs::scan_runs`: every missing record is skipped as vanished, including a still-present run directory with no record. Resample the parent directory identity on a missing record. A disappeared run does not hold keys. A present run with no readable record yields `lane_unreadable` for every requested key. If the record appeared during the check, re-read it once using the bounded reader. If the result is still ambiguous, fail closed. Preserve a missing entire state roster as the clean-state case. A bad roster entry, invalid object, unknown owning role or undecidable process identity follows the existing unreadable path.

## State and ownership

Resolve the destination state once and pass it to the check; allocate no lock, reservation or run record. An unreadable record has priority over ordinary collisions, and a request without item keys has no lane decision to make (`lane_guard.rs::check_keys`). A refusal identifies the run directory without exposing prompt contents.

## Call paths

The Rust `lane-admit` command is invoked at the local native queue and launch in `src/plangraph/spawner/overflow.py::native_queue_card` and `::native_spawn`; an MCP forwarding origin accepts no ownership on behalf of a worker. The destination invokes the same command with its own state. The native reply retains the existing reason mapping at `rust/pg-spawnd/src/placement.rs::native_call`. No Python changes are needed.

## Reuse

Use `rust/pg-spawnd/src/record_file.rs::read_json` and its bounded private record semantics, `lane_launch.rs::check_writer_lanes` and the existing typed admission marker.

## Tests

- `destination_admission_refuses_run_directory_without_its_record` drives the real `lane-admit` entry with a present, empty run directory and a valid item. Assert named `lane_unreadable`, local precedence over an ordinary collision and zero admission writes. The base admits or emits the collision.
- `destination_admission_distinguishes_a_vanished_run_from_unknown_ownership` covers the resample with deterministic filesystem injection and retains the keyless, terminal, stopped and remote-receipt controls.

## Non-goals

Atomic reservation belongs to LANE-GUARD-MCP-DISPATCH. Keep remote branch authorization and override policy with their existing owners.

## Acceptance

Run the card checks and prove the Rust MCP-side and destination-side diagnostics agree. Restart the deployed spawner MCP service as the attended deployment step. No data migration is required.
