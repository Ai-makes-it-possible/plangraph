# SESSION-CLOSE-SYSTEMD-TICK-TEST

- plan_source. Supplied keeper item plangraph:SESSION-CLOSE-SYSTEMD-TICK-TEST, batch sb13-1102, 2026-12-21 12.33 UTC. Brief SHA-256 3e877a3704b3561587b0539ced6326bd282df9be537d1538e94341fe95e7c300
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. f0643fd80de1c9d34ebe49445c799604f6ec0e8a086029734a7303254ed1b55e
- tree SHA-256. 0b6cb77ad493581726a23b5937243af42682683177b3c8ff4ef22755bd12f2fc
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

- E2. Use an injected bus probe to exercise the witness preflight offline. Run the parser against the tracked service fixture and check that the offline probe cannot claim live success. This worker check requires neither a user manager nor a live session.

## Reuse

Read service settings from the tracked unit fixture so the test exercises its real KillMode, timeout and command. Use the wrapper sidecar for identity and existing proc parsing for positive liveness. The unit on main already has the expected settings, so edit it only under a separately confirmed deployment scope if the witness proves an incompatibility. Use the launch prerequisite’s read_claim_sidecar in rust/pg-session-resume/src/launch.rs for the runtime identity, the findings fixture paths from contract.rs, and the shared state fixture from rust/pg-session-resume/tests/common/mod.rs.

## Tests

The renderer’s changed marker denotes a check affected by the implementation. The test status and tree label identify whether its function is new on this base.

- X1. E1, changed. cargo target systemd::resumed_writer_survives_transient_user_tick_and_receives_findings. Asserts B2's observable. New test in rust/pg-session-resume/tests/systemd.rs. Use two real transient ticks, assert the receipt and child liveness, and print SYSTEMD_TICK_PASS only after verified cleanup. Print SYSTEMD_TICK_SKIP bus-unavailable in ordinary mode when the bus is missing. In required mode, the same condition fails.
- X2. E2, changed. cargo target systemd::systemd_tick_offline_preflight_and_unit_contract. Asserts B1's observable. New test in rust/pg-session-resume/tests/systemd.rs. Use the tracked unit and a stub user-bus probe. Assert the parsed command, timeout and KillMode and the exact skip marker without starting a child. Required mode with an absent bus refuses, and no offline path can print the live PASS marker.

## Non-goals

Keep manual timer enablement under S2. Keep the test from depending on a real agent or live user records.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E2 | The offline preflight checks the service properties and distinguishes a skip from a live pass. | X2 |
| B2 | E1 | A systemd user-manager host at the tested revision proves the resumed child survives and receives its prompt. | X1<br>judged: the delivery worker may lack a user bus / the required-mode command exits zero and prints SYSTEMD_TICK_PASS / exact-revision unskipped user-manager log |

Run the card’s check command: `cargo nextest run --offline --locked --manifest-path rust/Cargo.toml --no-tests=fail -p pg-session-resume -E 'binary(=systemd) & test(=systemd_tick_offline_preflight_and_unit_contract)'`.

Run B2 from the repository root on an authorized user-manager host at the reviewed revision. Capture the output and attach it along with the exit and revision. The required command accepts only a successful nextest exit and a separate PASS line.

`out=$(PG_REQUIRE_SYSTEMD_TICK=1 cargo nextest run --offline --locked --manifest-path rust/Cargo.toml --no-tests=fail -p pg-session-resume --success-output final -E 'binary(=systemd) & test(=resumed_writer_survives_transient_user_tick_and_receives_findings)' 2>&1) || { printf '%s\n' "$out" >&2; exit 1; }; printf '%s\n' "$out"; printf '%s\n' "$out" | grep -Eq '^[[:space:]]*SYSTEMD_TICK_PASS[[:space:]]*$'`.

## Prerequisites for dispatch

The docs-map owner registers the proposed keeper item plangraph:SESSION-CLOSE-DOCS-MAP and lands its mapping of rust/pg-session-resume/** to docs/SESSION-LIFECYCLE.md before this card is admitted. Compute the canonical fragment from that exact source pattern with rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path, and reconcile docs-map.d/unmapped.json if the mapping covers existing inventory paths.

The implementation card uses the already-landed mapping. It carries no unresolved fragment path or policy edit.
