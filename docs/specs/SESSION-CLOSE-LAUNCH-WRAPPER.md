# SESSION-CLOSE-LAUNCH-WRAPPER

- plan_source — Supplied keeper item `plangraph:SESSION-CLOSE-LAUNCH-WRAPPER`, batch sb13-1102, 2026-12-21 12.33 UTC.
- base commit — `38e38aaee`.
- card SHA-256 — `a4f68e3eab31fe30d8b41c277cbc10d1f1c1d00f8dfdda70656c7536c7912d4e`.
- tree SHA-256 — `138bf5af5aa0bb4e42df0a302aa9e34b6ce7b94b42768cfa3353a3222f02f388`.
- evidence_after_deploy — Deploy with resume support before the systemd witness.

## Objective

Record the claim wrapper and child identity durably before findings can be accepted.

## Decision sources

D-6826 slice 3. The old off-main find_process, launch_start and process_holds_prompt names have no definitions on this base. The live process identity contract comes from rust/pg-session-resume/src/system.rs::classify and the launch record schema in docs/SESSION-LIFECYCLE.md.

## State and ownership

The tick owns the durable claim with claim ID, lane, round, transcript offset and worktree. The wrapper owns a locked claim sidecar outside launch/sessions. It persists its PID and start time before starting the child, then records child PID and start time, successful exec and eventual child exit. If it cannot persist owner identity, it does not deliver. If it cannot determine whether a child received argv, the tick treats that claim as uncertain and uses only claim-bound recovery evidence.

## Call paths

E1. Add pg-session-resume launch --claim ID at rust/pg-session-resume/src/main.rs::run. Run a detached wrapper process group with PG_RESUME_CLAIM and exact worktree. Pass the original handle and whole prompt as one argv element, without shell evaluation. Recovery adopts only sidecar identity tied to claim, cwd and start time. The wrapper stage is callable from the later tick state machine. Land after the findings-contract slice because both edit the same CLI/module roots and lifecycle guide. When scope overlaps, rebase and retain the earlier entry point.

## Reuse

Reuse rust/pg-session-resume/src/lock.rs::Lock, rust/pg-session-resume/src/record.rs::write_private and the existing Linux process identity inspection. Extend rust/pg-session-resume/src/host.rs::Host only with the launch and liveness operations needed by the later tick. Keep rust/pg-session-resume/src/system.rs::proc_start_ticks as the stat parser.

## Tests

- **X1 · E1 · B1 · new** — `rust/pg-session-resume/tests/launch.rs` / `sidecar_has_wrapper_identity_before_child_argv_is_delivered`. Use the wrapper CLI and a fixture that verifies the owner sidecar exists on entry and that exact argv and child exit are recorded.
- **X2 · E1 · B2 · new** — `rust/pg-session-resume/tests/launch.rs` / `killed_tick_leaves_a_recoverable_launch`. Interrupt the caller after spawn and recover only the same claim. Reject unrelated or reused identity and exclude sidecars from the launch record scan.
- **X3 · E1 · B1 · new** — `rust/pg-session-resume/tests/launch.rs` / `sidecar_records_child_exit_after_writer_exited`. Assert the sidecar retains original identity and records exit for a short-lived fixture writer.
- **X4 · E1 · B2 · new** — `rust/pg-session-resume/tests/launch.rs` / `unrelated_shell_with_handle_and_resume_flag_is_never_adopted`. Confirm an unrelated fixture process with matching visible text cannot replace the recorded child.
- **X5 · E1 · B2 · new** — `rust/pg-session-resume/tests/launch.rs` / `adoption_needs_claim_env_cwd_and_start_time`. Exercise one mismatching field per fixture and ensure each refuses identity adoption.
- **X6 · E1 · B2 · new** — `rust/pg-session-resume/tests/launch.rs` / `sidecar_is_not_loaded_as_a_launch_record`. Run the production record loader against the fixture state and assert it discovers only its launch record.

## Non-goals

Leave pending selection, receipt consumption and retry limits to SESSION-CLOSE-RESUME-ON-FINDINGS. The wrapper does not search command lines for candidate writers.

## Acceptance

B1. Verify persisted launch ordering and byte-preserving argv. B2. A lost tick leaves one recoverable claim and cannot cause unrelated process adoption.

Run `cargo test --offline --locked --manifest-path rust/Cargo.toml -p pg-session-resume --test launch`.

## Open questions

- Q1. How is an OpenCode exec receipt distinguished from an attempted spawn? A (default) Use positive exec confirmation for the exact claim and persist receipt state before allowing settlement. B Require a harness-level acknowledgement if the launcher cannot distinguish exec from failure.

Resolve the docs-map placeholder through the repository fragment naming rule before dispatch. New source and test mappings must point to the documentation in the write set.
