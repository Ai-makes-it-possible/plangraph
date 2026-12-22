# SESSION-CLOSE-LAUNCH-WRAPPER

- plan_source. Supplied keeper item plangraph:SESSION-CLOSE-LAUNCH-WRAPPER, batch sb13-1102, 2026-12-21 12.33 UTC. Brief SHA-256 3e877a3704b3561587b0539ced6326bd282df9be537d1538e94341fe95e7c300
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 897ee7ca55dab66eb53d25c3bc2e2cca9d30bd6d0114e12db9b31abe62163478
- tree SHA-256. 8d4224663985f489c9e69209dae7a18ed0052efbad5f91f88a3d3deab33b2ebc
- evidence_after_deploy. Deploy with resume support before the systemd witness.

## Objective

Record the claim wrapper and child identity durably before findings can be accepted.

## Decision sources

D-6826 slice 3. The old off-main find_process, launch_start and process_holds_prompt names have no definitions on this base. The live process identity contract comes from rust/pg-session-resume/src/system.rs::classify and the launch record schema in docs/SESSION-LIFECYCLE.md.

## State and ownership

The tick persists the claim ID, lane, round, transcript offset and worktree before starting the wrapper. For each validated claim, the wrapper locks <state>/launch/resume-claims/<claim>.lock and writes <state>/launch/resume-claims/<claim>.json by private atomic rename. The lock file is a stable, separate inode and is never renamed, unlinked or used as JSON. A duplicate wrapper refuses while the lock is held and also refuses any claim with a recorded delivered child after unlock. The wrapper holds the lock until child exit is recorded. Persist and sync wrapper PID and start time before starting the child, then persist child PID/start, positive exec and eventual exit. A failed owner write sends no prompt. Recover unknown outcomes conservatively from claim identity and actual receipt.

## Call paths

- E1. Add pg-session-resume launch --claim ID at rust/pg-session-resume/src/main.rs::run. Run a detached wrapper process group with PG_RESUME_CLAIM and exact worktree. Pass the original handle and whole prompt as one argv element, without shell evaluation. Recovery adopts only sidecar identity tied to claim, cwd and start time. The wrapper stage is callable from the later tick state machine. Land after the findings-contract slice because both edit the same CLI/module roots and lifecycle guide. When scope overlaps, rebase and retain the earlier entry point. The supervisor may observe the stable lock or the sidecar, but never probes liveness by locking the replaceable JSON inode. Call the findings slice’s read_findings_pair in rust/pg-session-resume/src/contract.rs with the claim-bound lane, round and reviewed head before constructing argv. A missing or invalid pair cannot spawn the child. The published pair’s exact validated string is the only prompt argv element. Expose `read_claim_sidecar(state_dir: &Path, claim: &str) -> Result<Option<ClaimSidecar>, LaunchError>` in the new rust/pg-session-resume/src/launch.rs for the later tick and fixture. It reads the claim-specific JSON, binds its recorded claim identity and never acquires the replaceable JSON inode as a lock.

## Reuse

Reuse rust/pg-session-resume/src/lock.rs::Lock, rust/pg-session-resume/src/record.rs::write_private and the existing Linux process identity inspection. Extend rust/pg-session-resume/src/host.rs::Host only with the launch and liveness operations needed by the later tick. Keep rust/pg-session-resume/src/system.rs::proc_start_ticks as the stat parser.

rust/pg-session-resume/src/lock.rs::Lock owns only the .lock inode. rust/pg-session-resume/src/record.rs::write_private owns only the .json replacement. Update the existing Fake Host alongside its new required interface.

## Tests

The renderer’s changed marker denotes a check affected by the implementation. The test status and tree label identify whether its function is new on this base.

- X1. E1, changed. cargo target launch::sidecar_has_wrapper_identity_before_child_argv_is_delivered. Asserts B1's observable. New test in rust/pg-session-resume/tests/launch.rs. Use the wrapper CLI and a fixture that verifies the owner sidecar exists on entry and that exact argv and child exit are recorded.
- X2. E1, changed. cargo target launch::killed_tick_leaves_a_recoverable_launch. Asserts B2's observable. New test in rust/pg-session-resume/tests/launch.rs. Interrupt the tick and atomically rewrite the JSON while a fixture wrapper holds the stable lock. Verify the same claim remains recoverable, a second wrapper cannot launch, and observation never truncates the sidecar.
- X3. E1, changed. cargo target launch::sidecar_records_child_exit_after_writer_exited. Asserts B1's observable. New test in rust/pg-session-resume/tests/launch.rs. Assert the sidecar retains original identity and records exit for a short-lived fixture writer.
- X4. E1, changed. cargo target launch::unrelated_shell_with_handle_and_resume_flag_is_never_adopted. Asserts B2's observable. New test in rust/pg-session-resume/tests/launch.rs. Confirm an unrelated fixture process with matching visible text cannot replace the recorded child.
- X5. E1, changed. cargo target launch::adoption_needs_claim_env_cwd_and_start_time. Asserts B2's observable. New test in rust/pg-session-resume/tests/launch.rs. Exercise one mismatching field per fixture and ensure each refuses identity adoption.
- X6. E1, changed. cargo target launch::sidecar_is_not_loaded_as_a_launch_record. Asserts B2's observable. New test in rust/pg-session-resume/tests/launch.rs. Run the production record loader against the fixture state and assert it discovers only its launch record.

## Non-goals

Leave pending selection, receipt consumption and retry limits to SESSION-CLOSE-RESUME-ON-FINDINGS. The wrapper does not search command lines for candidate writers.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Verify persisted launch ordering and byte-preserving argv. | X1 X3 |
| B2 | E1 | A lost tick leaves one recoverable claim and cannot cause unrelated process adoption. | X2 X4 X5 X6 |

Run the card’s check command: `for selected in 'binary(=launch) & test(=sidecar_has_wrapper_identity_before_child_argv_is_delivered)' 'binary(=launch) & test(=killed_tick_leaves_a_recoverable_launch)' 'binary(=launch) & test(=sidecar_records_child_exit_after_writer_exited)' 'binary(=launch) & test(=unrelated_shell_with_handle_and_resume_flag_is_never_adopted)' 'binary(=launch) & test(=adoption_needs_claim_env_cwd_and_start_time)' 'binary(=launch) & test(=sidecar_is_not_loaded_as_a_launch_record)'; do cargo nextest run --offline --locked --manifest-path rust/Cargo.toml --no-tests=fail -p pg-session-resume -E "$selected" || exit $?; done`.

## Prerequisites for dispatch

The docs-map owner registers the proposed keeper item plangraph:SESSION-CLOSE-DOCS-MAP and lands its mapping of rust/pg-session-resume/** to docs/SESSION-LIFECYCLE.md before this card is admitted. Compute the canonical fragment from that exact source pattern with rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path, and reconcile docs-map.d/unmapped.json if the mapping covers existing inventory paths.

The implementation card uses the already-landed mapping. It carries no unresolved fragment path or policy edit.

## Open questions

- Q1. How is an OpenCode exec receipt distinguished from an attempted spawn? A (default) Use positive exec confirmation for the exact claim and persist receipt state before allowing settlement. B Require a harness-level acknowledgement if the launcher cannot distinguish exec from failure.
