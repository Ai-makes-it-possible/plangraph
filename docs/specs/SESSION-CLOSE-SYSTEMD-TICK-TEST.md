# SESSION-CLOSE-SYSTEMD-TICK-TEST

- plan_source — Supplied keeper item `plangraph:SESSION-CLOSE-SYSTEMD-TICK-TEST`, batch sb13-1102, 2026-12-21 12.33 UTC.
- base commit — `38e38aaee`.
- card SHA-256 — `d3807831bc09ac67cf2373da51c22ad1d3a80fb433feb35b634a1f59837a4a95`.
- tree SHA-256 — `1e5ea6173c4697d9b806de7d5893ebe0a007c7adf383c23770b57bd9f7e3adb9`.
- evidence_after_deploy — Required. Retain the exact-revision non-skipped user-manager receipt before S2.

## Objective

Prove the deployed timer tick leaves a resumed writer alive with the exact findings after the service exits.

## Decision sources

D-6826 slice 5. deploy/systemd/pg-session-resume.service:6 runs tick and the service uses KillMode=process. The pinned checkout has no rust/pg-session-resume/tests/systemd.rs. The historical test is therefore a new Rust target.

## State and ownership

The fixture owns its isolated state, fake writer and uniquely named transient user unit. Reap its own wrapper and child on all test exits. The service consumes the deployed tick arguments and process attributes. A bus preflight may report a skip. A skip supplies no deploy evidence.

## Call paths

E1. Run the real tick twice through the user manager in isolated state. The first tick claims and starts the wrapper; the second observes the same sidecar and settles it. Check that the writer survives unit exit with the wrapper-recorded PID and start identity, that it gets byte-exact prompt argv, and that the second tick produces the intended acknowledgement.

## Reuse

Read service settings from the tracked unit fixture so the test exercises its real KillMode, timeout and command. Use the wrapper sidecar for identity and existing proc parsing for positive liveness. The unit on main already has the expected settings, so edit it only under a separately confirmed deployment scope if the witness proves an incompatibility.

## Tests

- **X1 · E1 · B1 · new** — `rust/pg-session-resume/tests/systemd.rs` / `resumed_writer_survives_transient_user_tick_and_receives_findings`. Exercise two real transient ticks, assert receipt and child liveness after unit exit, and require bounded cleanup.

## Non-goals

Keep manual timer enablement under S2. Keep the test from depending on a real agent or live user records.

## Acceptance

B1. Record a passing unskipped result from a host with a systemd user manager at the tested revision. A reviewer without a user bus can read that result and use the fixture test for review.

Run `cargo test --offline --locked --manifest-path rust/Cargo.toml -p pg-session-resume --test systemd -- --nocapture`.

Resolve the docs-map placeholder through the repository fragment naming rule before dispatch. New source and test mappings must point to the documentation in the write set.
