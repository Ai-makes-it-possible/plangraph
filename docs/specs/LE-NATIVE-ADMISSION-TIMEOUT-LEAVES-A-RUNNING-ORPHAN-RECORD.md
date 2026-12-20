# Settle native base-admission timeouts on the original run

plan_source: Keeper digest for plangraph:LE-NATIVE-ADMISSION-TIMEOUT-LEAVES-A-RUNNING-ORPHAN-RECORD. D-7207, router rule 3.65, and the D-7289 handshake in LE-SPAWN-CLI-STALE-CHECKOUT-ADMISSION-TIMEOUT.
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: 4a5b04aeb2b7959a0be31a7afb0cd058595961dcfb457579a23dfcf2c98febd0
tree SHA-256: bc9309e84360a4d4287968f2f4962b15b4ca58ff83ca4f2e783d1ef0d736d6a0
evidence_after_deploy: After the separately approved rollout, record one fault-injected native admission response and the owner record with the same ID, the named wait, and verified supervisor exit.

## Objective

Return the original native run on an admission deadline and leave that run failed with a named blocking step once the owner has reaped its supervisor.

## Decision sources

- The incident reports two IDs for one request. At the pinned base, `overflow.py:955–1005` writes the request and a running record before the Cargo lease and process start. It adds the task only at `src/plangraph/spawner/overflow.py:1041`. The detached deadline uses a difference of `service.tasks` keys and writes another refusal at `src/plangraph/spawner/base_fresh.py:468–504`. Neither the task map nor latest-record ordering proves request ownership.
- D-7207, D-7250 and the one Rust engine in router rule 3.65 govern ownership. D-7289 assigns the shared Rust handshake and its wait progress to `LE-SPAWN-CLI-STALE-CHECKOUT-ADMISSION-TIMEOUT`. Implement this specialization on top of that handshake in the same integration or after it. The older Rust patch at `4d956c78a` is evidence for timing and reaping bounded Git admission, including reporting the active Git step. Its file layout differs from the pinned base and its Git fix alone leaves the pre-process publication window.
- Use the handshake's monotonic admission budget and settled queue semantics. A durable placement queue receipt ends that handshake. The worker gets a new bounded base-admission interval when it takes ownership of a queued launch. The fresh native success boundary is the durable `base_admitted=true` write in `rust/pg-spawnd/src/native_writer.rs:460–467`. Git fetch/pin, worktree creation and disk recheck may all run before it. Later writer work belongs to the run lifetime.

## State and ownership

The executing host owns the admitted request, one run ID and its child identity. Bind the existing request correlation to that ID before publishing the first run record or waiting for a lease. Persist the handoff with the private request before starting the supervisor. Until that start, the same Rust owner can prevent launch without signalling anything. After start it verifies the recorded process birth identity and uses the owning process group, waiting for termination and reaping its child. Publish timeout intent before aborting base preparation so later writers can see the winning terminal decision. Arbitrate deadline versus the durable success publication under the same per-run mutation lock. If success is already published, return the accepted run. If the deadline wins, prevent the first Codex turn and discard late success. Retain `kill_incomplete` when the owner cannot prove termination and return that same ID with the unfinished cleanup diagnostic.

Record `failed`, `reason=base_admission_timeout`, `error=base_admission_timeout`, exit 1, end time and the handshake's typed last wait on the original record after cleanup. With no allocation, use the existing single refusal record. Reconcile a dead admission launcher on owner restart using its persisted request/run identity and verified process evidence, including a crash before start and a launch outcome that is still unknown. Release only worktree/ref resources recorded as created for this request, through the existing ownership checks. Publication is idempotent and preserves unrelated runs and established continuations. Commit the terminal record through `rust/worker-core/src/run/lifecycle.rs::publish` and keep its settled-stop precedence.

## Call paths

- The installed CLI's shared handshake handles the legacy foreground/detached callers at `src/plangraph/spawner/cli.py:215–237,529–540`. The Rust MCP dispatch routes native cards through `rust/pg-spawnd/src/spawn.rs:292–296`, `placement.rs::native_spawn` and `::spawn_adapter`. Have those doors use the same request/result binding. Forwarded launches acknowledge or settle on the placed worker. If the owner cannot be reached, report the known request/run as unsettled through existing owner lookup and retry; the caller must never mint a replacement record for it.
- The shared handshake prerequisite owns the legacy cutover lines. Move native record allocation, Cargo lease wait, supervisor start/finish and pre-admission acknowledgement out of `src/plangraph/spawner/overflow.py::native_spawn` into the Rust admission command. Keep the existing caller signature as a thin compatibility entry with only deletions and one Rust invocation line under D-7250. The implementation commit carries the corresponding Python-Edit trailer. Pass the placed card/options and setup inputs through that line; Rust owns validation, locks, bookkeeping and the decision to detach. The Python wrapper must await the same owner result on legacy CLI and MCP calls, including `src/plangraph/spawner/mcp.py:331–343`.
- In `native_writer_commands.rs::execute`, register the exact supervisor before any Git preparation. In `native_writer_host.rs::Host::prepare_at` and `native_writer_base.rs::Host::pin_ref` use the remaining budget from the worker admission owner. Capture and reap Git children with the existing bounded process-group primitives and report the wait stage before entering it. Update the record before releasing the supervisor guard so a simultaneous poll sees the same answer.

## Reuse

Keep `writer_control::supervisor_guard`, the native ownership checks and native writer capacity gate, the worker lifecycle publisher and its timeout-wins merge, and the owner result/wait in `rust/pg-spawnd/src/run_owner_client.rs`. Extend the shared deadline protocol from D-7289 with native run/attempt binding. Legacy route and SSH decisions remain adapter inputs. Use `4d956c78a` to identify Git waits that need the same deadline.

## Tests

- `native_deadline_before_supervisor_start_returns_allocated_run` drives the installed spawn with a blocked Cargo lease, captures the allocated run ID while admission waits, and sees exactly that failed ID, a named lease wait, no process/worktree, and no refusal sibling. A concurrently launched different request and a completed placed queue receipt are controls.
- `native_deadline_reaps_base_fetch_and_returns_owner_receipt` drives native admission from the CLI and the MCP spawn tool using a fixture Git child that blocks inside an explicit base fetch, including a forwarded-worker fixture. Assert the caller, result and worker share the ID, only one failure exists, both child and supervisor are reaped, and the next invocation can take the slot. Compare with the same command when the fetch completes before the deadline and with the exit after timeout. Base can mint the second ID or retain a running owner record.
- `native_admission_restart_recovers_only_owned_unsettled_request` stops the owner before process creation and just after creation in distinct runs. Verify the restart fails and frees only the owned request for which no live or ambiguous launch remains. Race a committed `base_admitted` receipt against the deadline, and verify a late save cannot overwrite the same-ID timeout. Use barriers and a test clock or short injected deadline in Rust instead of waiting for the production budget.

## Non-goals

The installed command freshness rule belongs to the D-7289 companion. This item covers native pre-admission identity, termination and reporting. Changing Git target eligibility, post-admission idle limits, or fleet activation is outside this slice.

## Acceptance

Run `cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test native_admission_timeout` and `cargo test --manifest-path rust/Cargo.toml -p pg-worker-core --lib admission_timeout`. Require the same ID in the owner store and CLI/MCP receipt in every allocated timeout case and leave no running orphan after proven cleanup.
