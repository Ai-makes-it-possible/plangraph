# NATIVE-LAUNCH-PARENT-HANDOFF

plan_source: Supplied keeper digest and the native receipt and session contracts at the pinned base.
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: 6c895a082a4fe990f4d5920c406297a4395bac54ff6c6e00ae14826a4a29fac6
tree SHA-256: bc0038be7ceb731955b2b3dc44d964ae9f6e59531207a6daca49c56eddd3374a
evidence_after_deploy: Record one remote terminal receipt, one explicit resume and one disk or cache recovery through the parent tick, with restart and duplicate-delivery results.

## Objective

Have the plan-order launcher and its parent session settle native writer handoffs from owner receipts and retain resource retries across admission windows.

## Decision sources

Use the structured JSON acknowledgement from the normal spawner and the authoritative run receipt at the owner. Bind parent session, requested launch identity, run ID and owner host from those fields. `rust/pg-spawnd/src/session/external_run.rs::register` already persists `parent_session`. `rust/pg-spawnd/src/run_owner_wait.rs::{read,wait,wait_spawn}` already follows remote owner data and continuation children. Launcher exit output is diagnostic. Return a nonzero launcher result when JSON records a refusal or failure, even if the underlying process returned zero. A transport failure with no bound final receipt is unknown and goes into reconciliation. An admitted running or queued acknowledgement is recorded as pending, and parent completion requires a terminal owner observation. Explicit resume is a new generation of the same run, as `rust/pg-spawnd/src/native_writer_commands.rs::reopen` preserves prior execution fields and clears the ended state.

## State and ownership

Extend the existing parent launch state with one durable record keyed by parent and existing launch request identity. The launcher writes intent atomically before dispatch, stores normalized acknowledgement and owner identity, and exposes the effective exit/status. The parent tick takes the existing per-parent lock, reconciles pending intent via the same request identity and receipt store, and applies only observations bound to that owner, run and generation. Store latest applied event identity and projected parent disposition in the same atomic write. Replays of duplicate, stale or wrong-owner events leave state unchanged. Terminal before resume remains visible as a prior generation. Resume of a completed old generation cannot trigger an unrelated new launch. A crash releases the local lock and leaves pending state recoverable. A dry run does neither dispatch nor mutation.

Disk headroom and build-cache contention use structured refusal or stage evidence from the owner, with a persisted retry reason, attempt number and retry-not-before. Use the existing parent tick cadence and its retry window, independent of the synchronous spawner admission timeout. On each eligible tick read the current receipt first. Reuse the saved request identity until absence of effect is confirmed. Only a definitive no-launch resource refusal can start a new admission attempt, with derived attempt identity and unchanged request. A started run with a recoverable pause resumes the same owned session when its resume contract permits. Unknown transport, auth and validation outcomes never auto-launch a replacement. Stop retrying after terminal non-resource refusal, cancellation, or loss of parent authorization.

## Call paths

Add a Rust command under the existing fleet-launch dispatcher for the external plan-order wrapper. Its launch action passes the original spawn request with parent binding through the normal native spawn path, validates JSON and persists the result, including refusals lacking a started process. Its parent tick performs reconciliation using the owner-aware reader, including when the parent is on another host. Project updates through the existing native round ingest path (`rust/pg-spawnd/src/session/round_cli.rs::ingest_native_runs`). Explicit resume writes ownership, generation and resume event as one owner-record update before it becomes discoverable. Preserve existing continuation linkage and relative handoff behavior. Provide the wrapper contract in deployment docs and use it for the live acceptance. Register the fixture as fleet_launch_native_parent in the existing custom test runner and its list/exact protocol. The external plan-order script is outside the pinned source checkout and its owner switches it under the existing deployment process.

## Reuse

Use the existing session paths, run receipt transport, request identity, round ingestion and native writer resource refusal fields. Use the existing external-action intent/reconcile model for uncertain delivery. Reuse the fixture owner capabilities used by `tests/fleet_ps` and `tests/fleet_launch/parent.rs`.

## Tests

- `native_parent_launch_exits_nonzero_on_structured_refusal_or_failure` invokes the compiled launcher with zero shell exit and refused/failed JSON, success-looking text with malformed JSON, and an admitted record. Assert persisted acknowledgement and appropriate exit/state in each case.
- `native_parent_consumes_remote_terminal_then_explicit_resume_once` uses a remote owner fixture with a delayed terminal result, then a higher resume generation and new terminal result. Crash and restart the parent between observations. Assert each event applies once, a stale replica cannot roll it back, and a wrong-owner record is refused.
- `native_parent_retries_resource_refusal_after_admission_window` drives ticks with a fixture clock and a disk/cache refusal past the admission limit. Verify bounded repeated attempts, no duplicate dispatch while unknown, restart persistence, eventual explicit resume or new admission as applicable and final projected state.

## Non-goals

Changing the admission window, adding a second owner receipt store, and interpreting terminal outcomes from human-formatted launcher output.

## Acceptance

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test fleet_launch_parity -- --exact fleet_launch_native_parent && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test fleet_ps
```
