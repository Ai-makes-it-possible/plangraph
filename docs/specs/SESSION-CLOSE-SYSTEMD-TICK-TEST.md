# SESSION-CLOSE-SYSTEMD-TICK-TEST

- plan_source. Supplied keeper item plangraph:SESSION-CLOSE-SYSTEMD-TICK-TEST, batch sb13-1102, 2026-12-21 12.33 UTC. Brief SHA-256 3e877a3704b3561587b0539ced6326bd282df9be537d1538e94341fe95e7c300
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. dbd48b88e6beb214dfc977c4ddbf873cd52b5d12e3884d7b88e818ed5f45dd12
- tree SHA-256. c126fc2504306474a0221df03bdd286be4e5658604d2fc5253c736d9345b41ce
- evidence_after_deploy. Required. Retain the exact-revision non-skipped user-manager receipt before S2.

## Objective

Prove the deployed timer tick leaves a resumed writer alive with the exact findings after the service exits.

## Decision sources

D-6826 slice 5. deploy/systemd/pg-session-resume.service:6 runs tick and the service uses KillMode=process. The pinned checkout has no rust/pg-session-resume/tests/systemd.rs. The historical test is therefore a new Rust target.

SESSION-CLOSE-LAUNCH-WRAPPER and SESSION-CLOSE-RESUME-ON-FINDINGS must land before the systemd target is admitted. Use their claim and receipt behavior rather than a systemd-only stand-in implementation.

## State and ownership

The fixture owns its isolated state, fake writer and uniquely named transient user unit. Reap its own wrapper and child on all test exits. The service consumes the deployed tick arguments and process attributes. A bus preflight may report a skip. A skip supplies no deploy evidence.

## Call paths

- E1. Run the real tick twice through the user manager in isolated state. The first tick claims and starts the wrapper; the second observes the same sidecar and settles it. Check that the writer survives unit exit with the wrapper-recorded PID and start identity, that it gets byte-exact prompt argv, and that the second tick produces the intended acknowledgement.

## Reuse

Read service settings from the tracked unit fixture so the test exercises its real KillMode, timeout and command. Use the wrapper sidecar for identity and existing proc parsing for positive liveness. The unit on main already has the expected settings, so edit it only under a separately confirmed deployment scope if the witness proves an incompatibility.

## Tests

The renderer’s changed marker denotes a check affected by the implementation. The test status and tree label identify whether its function is new on this base.

- X1. E1, changed. cargo target systemd::resumed_writer_survives_transient_user_tick_and_receives_findings. Asserts B1's observable. New test in rust/pg-session-resume/tests/systemd.rs. Exercise two real transient ticks, assert receipt and child liveness, and print the named PASS marker only after verified cleanup. On a missing bus report SKIP in ordinary mode and fail in required mode.

## Non-goals

Keep manual timer enablement under S2. Keep the test from depending on a real agent or live user records.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Record a passing unskipped result from a host with a systemd user manager at the tested revision. A reviewer without a user bus can read that result and use the fixture test for review. | X1 |

Run the card’s check command: `PG_REQUIRE_SYSTEMD_TICK=1 cargo nextest run --offline --locked --manifest-path rust/Cargo.toml --no-tests=fail -p pg-session-resume --success-output final -E 'binary(=systemd) & test(=resumed_writer_survives_transient_user_tick_and_receives_findings)'`.

## Prerequisites for dispatch

The docs-map owner must land a separate policy change mapping rust/pg-session-resume/** to docs/SESSION-LIFECYCLE.md before this card is admitted. Compute the canonical fragment from that exact source pattern with rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path, and reconcile docs-map.d/unmapped.json if the mapping covers existing inventory paths.

The implementation card uses the already-landed mapping. It carries no unresolved fragment path or policy edit.
