# NATIVE-LAUNCH-PARENT-HANDOFF

plan_source: Supplied keeper digest and the native receipt and session contracts at the pinned base.
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: bb120f9c94d20de99aae381baa13d6c982db3321d06a7ef7d2c420eab29f88c1
tree SHA-256: 0419f9f75e0d5be90e57ab89615b83a706cb7d078f083f5e6bedb0adeef8aece
evidence_after_deploy: Record one remote terminal receipt, one explicit resume and one disk or cache recovery through the parent tick, with restart and duplicate-delivery results.

## Objective

Have the plan-order launcher and its parent session settle native writer handoffs from owner receipts and retain resource retries across admission windows.

## Decision sources

Use the structured JSON acknowledgement from the normal spawner and the authoritative run receipt at the owner. Bind parent session, requested launch identity, run ID and owner host from those fields. For native writers, `src/plangraph/spawner/overflow.py::native_spawn` calls `src/plangraph/spawner/notify.py::annotate_native` at line 967. That annotator copies validated `card.parent_session` to `record.parent_session` on a `run_kind=native-codex` record. `native_writer_commands.rs::execute` clones that record from the admitted request at line 180. Pass the parent through the existing card field and verify the same value in the owner receipt. External registration produces `fleet-session` records and does not supply native binding. `rust/pg-spawnd/src/run_owner_wait.rs::{read,wait,wait_spawn}` already follows remote owner data and continuation children. Launcher exit output is diagnostic. Return a nonzero launcher result when JSON records a refusal or failure, even if the underlying process returned zero. A transport failure with no bound final receipt is unknown and goes into reconciliation. An admitted running or queued acknowledgement is recorded as pending, and parent completion requires a terminal owner observation. Explicit resume is a new generation of the same run, as `rust/pg-spawnd/src/native_writer_commands.rs::reopen` already increments `resume_number` and saves `resume_from` at lines 506–530. Use `resume_number` with legacy default zero.

## State and ownership

Extend the existing parent launch state with one durable record keyed by parent and existing launch request identity. The launcher writes intent atomically before dispatch, stores normalized acknowledgement and owner identity, and exposes the effective exit/status. The parent tick takes the existing per-parent lock, reconciles pending intent via the same request identity and receipt store, and applies only observations bound to that owner, run and generation. Store latest applied event identity and projected parent disposition in the same atomic write. Replays of duplicate, stale or wrong-owner events leave state unchanged. Terminal before resume remains visible as a prior generation. Resume of a completed old generation cannot trigger an unrelated new launch. A crash releases the local lock and leaves pending state recoverable. A dry run does neither dispatch nor mutation.

Add the optional owner receipt field `resource_retry` with `{kind,phase,action}`. `kind` is `disk_headroom` or `cache_lease_held`. `phase` is `admission` or `fast_checks`. `action` is `new_admission` or `resume`. In `rust/worker-core/src/work_disks.rs` and `cargo_build_target.rs`, give actual capacity failures a typed Rust cause at the floor check. Malformed pins, unavailable/mismatched mounts and configuration failures keep distinct non-retry causes. In `native_writer_commands.rs::execute`, publish the classified admission refusal with `ended` and `resource_retry` through the existing owner record writer before reporting it. In `native_writer.rs`, project `cache_lease_held` at the existing `infra_cause`/`fast_checks` producer when an owned resumable run ends after capacity retries. Test the producer's existing typed branch or exact internal category there. The parent reads only the structured field. A running `capacity_wait` alone never launches or resumes a duplicate.

The new parent policy is five retries after the initial launch. Delay the retries by 60, 120, 240, 480 and 900 seconds after observing the corresponding authoritative refusal or resumable end. Persist the first observation time as UTC epoch milliseconds, then set `retry_not_before = observed_at + delay` once for that attempt. Accept only one resource decision for a run generation. Use the existing parent tick cadence and stop scheduling when the cap is exhausted, the request is cancelled or authorization is lost. A tick can run an eligible retry after its deadline and never resets the counter after a restart. These are the parent policy values established by this spec. The spawner's synchronous admission window is independent. On each eligible tick read the current receipt first. Reuse the saved request identity until absence of effect is confirmed. Only a definitive no-launch resource refusal can start a new admission attempt, with derived attempt identity and unchanged request. A started run with a recoverable pause resumes the same owned session when its resume contract permits. Unknown transport, auth and validation outcomes never auto-launch a replacement. Stop retrying after terminal non-resource refusal, cancellation, or loss of parent authorization.

## Call paths

Add a Rust command under the existing fleet-launch dispatcher for the external plan-order wrapper. Its launch action passes the original spawn request with parent binding through the normal native spawn path, validates JSON and persists the result, including refusals lacking a started process. Its parent tick performs reconciliation using the owner-aware reader, including when the parent is on another host. Project updates through the existing native round ingest path (`rust/pg-spawnd/src/session/round_cli.rs::ingest_native_runs`). Consume the owner record's existing `resume_number` and `resume_from` atomically as the explicit-resume event. A resumed generation clears old `resource_retry` before the existing owner save. Preserve existing continuation linkage and relative handoff behavior. Provide the wrapper contract in deployment docs and use it for the live acceptance. Register the fixture as fleet_launch_native_parent in the existing custom test runner and its list/exact protocol. The external plan-order script is outside the pinned source checkout and its owner switches it under the existing deployment process.

## Reuse

Use the existing session paths, run receipt transport, request identity, round ingestion and native writer resource refusal fields. Use the existing external-action intent/reconcile model for uncertain delivery. Reuse the fixture owner capabilities used by `tests/fleet_ps` and `tests/fleet_launch/parent.rs`.

## Tests

- `native_parent_launch_exits_nonzero_on_structured_refusal_or_failure` invokes the compiled launcher with zero shell exit and refused/failed JSON, success-looking text with malformed JSON, and an admitted record. Assert persisted acknowledgement and appropriate exit/state in each case.
- `native_parent_consumes_remote_terminal_then_explicit_resume_once` uses a remote owner fixture with a delayed terminal result, then a higher resume generation and new terminal result. Crash and restart the parent between observations. Assert each event applies once, a stale replica cannot roll it back, and a wrong-owner record is refused.
- `native_parent_retries_resource_refusal_after_admission_window` drives ticks with a fixture clock and a disk/cache refusal past the admission limit. Assert all five backoff boundaries and a sixth retry refusal. Drive the named structured fields through the real initial admission and fast-check producer before testing the parent. A matching string with no structured field cannot trigger a retry. Verify bounded repeated attempts, no duplicate dispatch while unknown, restart persistence, eventual explicit resume or new admission as applicable and final projected state.

## Non-goals

Changing the admission window, adding a second owner receipt store, and interpreting terminal outcomes from human-formatted launcher output.

## Acceptance

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test fleet_launch_parity -- --exact fleet_launch_native_parent && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test fleet_ps
```
