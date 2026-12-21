# R6B-S2B-LEGACY-DAEMON-ADMISSION

plan_source: Supplied item contract for plangraph:R6B-S2B-LEGACY-DAEMON-ADMISSION, batch sb11-1102
base commit: 38e38aaee
card SHA-256: 31694a51c33d344316ce746277b9ca491284b3eaa5e547f546ad53fcecc75686
tree SHA-256: 3c65659eec16e5c5875ad8edb733a1104f82f5918eb20705461e2820cbc3d3a7
evidence_after_deploy: No live step. Attach the named test results and the review and CI receipts required by the item.

## Objective

Require bound daemon admission before each flagged legacy process launch.

## Decision sources

D-6806 authorizes bridge wiring. The S1A/S2A admission outcomes and S1B group requirements are the authority for creating a process. The shared compatibility runner creates subprocesses in `src/plangraph/spawner/runner.py`. Explicit, routed and split selection converge there via `src/plangraph/spawner/seat_spawn.py`. The existing writer-specific `lane-admit` command is a transport precedent.

Q1. The item names a bridge flag without giving its deployed key. Reuse the approved fleet key if the owner supplies one, or introduce a default-off key in the Rust boundary. The proposed default is to retain any existing deployed key. Ask the owner to confirm the name before implementation.

## State and ownership

Rust owns the pending ticket, bind and one-use execution proof. Correlate it to the exact run, role and target and consume it immediately before launching. Flag on with unavailable or refusing daemon, missing proof, forged proof or replay causes zero process creation. Release a proven failed pre-exec bind and retain uncertain or live bindings until the normal end proof. The compatibility process receives the existing launch result shape. Group paths keep the S1B whole-membership barrier.

## Call paths

E1/E2/E3. Own the `pg-spawnd admit|bind|release|exec` command wiring and its shared transaction before the parent completion card runs. Move the shared process-creation boundary into the Rust `exec` entry and replace the displaced Python call with a single Rust invocation, deleting the superseded lines under D-7207. This is the only planned Python bridge line. Preserve the flag-off argv, environment, streams, cwd, cancellation and exit mapping. Exercise the actual explicit, routed and split entry points with fixture transports and process counters.

## Reuse

Use the same admission engine as daemon start. Reuse the adapter transport shape at `rust/pg-spawnd/src/adapter.rs` and Rust launch handling at `rust/pg-spawnd/src/launch.rs`. Preserve the native writer path's distinct lane guard.

## Tests

- **E1**, new test in a changed file, `rust/pg-spawnd/tests/placement_spawn.rs`, `flagged_legacy_spawn_requires_bound_run` drives CLI explicit and routed compatibility spawn.
- **E2**, new test in a changed file, `rust/pg-spawnd/tests/placement_spawn.rs`, `split_legacy_spawn_uses_the_same_exec_barrier` drives split legacy spawn through a simulated daemon.
- **E3**, new test in a changed file, `rust/pg-spawnd/tests/placement_spawn.rs`, `legacy_bridge_off_preserves_process_creation` drives same entry with bridge disabled.

## Non-goals

Flag activation and the live canary belong to the parent R6B item.

Document this cut in `docs/spawner/LEGACY-ADMISSION.md`. The spawner area fragment covers the mapped reference within its line cap.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test placement_spawn` and the card smoke checks. Verify every listed E-row runs at its named target. Attach green CI and the item's required independent review.
