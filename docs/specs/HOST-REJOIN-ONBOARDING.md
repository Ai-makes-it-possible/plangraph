# HOST-REJOIN-ONBOARDING

- plan_source: Keeper item `plangraph:HOST-REJOIN-ONBOARDING` (operator digest, D-6615, D-6616, D-6623, D-6624, D-6632 and D-6655, imported design at 2ff31fbba).
- base commit: `e75569ca3`.
- card SHA-256: `3d1f46e5ef9ff6013eda13697ee0301e994a83815099334b9e2dbfc5c26128af`.
- tree SHA-256: `03b1d7390548a3279b5dfdeff8e1ea45ea9dcd2cbd524a7d49557628132fd25a`.
- evidence_after_deploy: Capture a held worker and a same-episode success receipt before new placement through each enrolled transport.

## Objective

Hold a returning worker out of placement after an outage exceeding ten minutes until its coordinator records successful onboarding.

## Decision sources

- Resolve aliases through the coordinator registry and use its existing worker store. Measure the outage from the first failed probe through the first successful probe. More than 600 seconds latches rejoining. Exactly 600 seconds and shorter outages retain current recovery. Maintenance holds admission through its declared window. Link recovery still emits its existing alert, with the affected IDs retained for onboarding (`rust/worker-core/src/worker_host.rs::State::advance`, `rust/worker-core/src/worker_host_liveness.rs::Store::observe_liveness`, `rust/pg-spawnd/src/worker_liveness.rs::registry_workers`).
- Start the configured sync unit through the host's registered transport. Require structured readback for every registered checkout with the fetched default tip and the actual head, including a saved branch when local changes had to be preserved. Use the sync owner's approved preservation workflow. A unit exit alone does not prove convergence. Require current verified executable and hook identities from the approved release and the installed check verdict. A missing readback, stale binary or hook, or malformed result holds the worker (`deploy/systemd/plangraph-host-sync.service`, `rust/plangraph-cli/src/host_sync_release/readback.rs::readback`, `rust/pg-spawnd/src/install_check.rs::execute`). The host-sync rollout already under review owns checkout and unit changes, so consume its readback contract and wait for it where the current unit cannot supply one (PR #1502).
- Delegate run reconciliation by a configured command with an explicit argv. Send canonical host, episode and the union of coordinator and last remote affected run IDs in one structured request. Consume one authoritative receipt per exact requested run, bound to the same host and episode. A missing adapter blocks nonempty inventories. Reject duplicate, unknown, malformed, queued or unresolved rows. Accept terminal, reattached or settled-dead rows per HOST-REJOIN-RUN-AUTHORITY. This gate does not mutate claims directly (`rust/pg-spawnd/src/worker_liveness.rs::inventory`, `rust/worker-core/src/worker_host_liveness.rs::Observation`, candidate `1e79d9f49`).
- Use the existing approved worktree sweep and require zero remaining eligible stale worktrees, measured disk and RAM above configured floors, and at least one successful configured leg probe. Record every sampled leg and each failed step. Check the registered guest rather than the transport endpoint for a WSL worker (`deploy/systemd/pg-worktree-sweep.service`, `rust/worker-core/src/hosts.rs::HostEntry`, `rust/pg-spawnd/src/worker_liveness.rs::remote`).

## State and ownership

The existing store owns the phase and the sequence for a worker outage. Default new fields safely on old records. A per-host execution lock excludes simultaneous gates while the observation lock remains available to probes. Snapshot episode and affected IDs under the observation lock. Before publishing, reacquire it and compare those fields, maintenance and reachability. Make the attempt durable before publishing ready. On failures and process exit leave rejoining, and retain affected IDs until the successful matching episode is committed. An interrupted success publication may replay the readbacks and idempotent run receipts (`rust/worker-core/src/worker_host.rs::Store`, `rust/worker-core/src/worker_host_liveness.rs::Store::set_maintenance`).

## Call paths

Add coordinator `pg-spawnd rejoin HOST`. Refuse an unmonitored, unreachable, maintenance-held or already-ready host. Check the phase before native automatic selection, explicit/named aliases and forwarding, using the monitor's host ID and state root. Existing package, host-launch and legacy overflow hold readers already look at worker state. Retain those readers. Give a forwarded worker only coordinator-confirmed new placements. The run authority item owns claim binding and its records (`rust/pg-spawnd/src/cli.rs`, `rust/pg-spawnd/src/session/placement.rs::Placement::choose`, `rust/pg-spawnd/src/session/remote.rs::launch`, `rust/worker-core/src/package_placement.rs::refusal`, `rust/worker-core/src/host_launch.rs`, `src/plangraph/spawner/overflow.py::worker_host_refusal`).

## Reuse

Import the episode and gate structure from candidate `1e79d9f49` after checking it against the pinned state store. Keep the existing watchdog outbox, active inventory field and transport checks. Replace the candidate's embedded text-based claim refusal handling with the adapter boundary above (`rust/pg-spawnd/src/worker_liveness.rs`, `rust/worker-core/src/worker_host_liveness.rs`).

## Tests

- `outage_over_ten_minutes_holds_through_healthy_probe` drives the real store against short, exact-boundary, long and declared maintenance episodes and verifies retained inventory.
- `rejoin_refuses_unsettled_run_and_lifts_only_matching_hold` drives the binary over fixture SSH/WSL for missing sync proof, stale install, stale worktree, failed floor, failed leg, absent or duplicated run proof, successful retry and a new outage during final publication.
- `rejoin_blocks_named_automatic_and_forwarded_placement` exercises normal launch preflight with aliases and checks no command is forwarded while held.

## Non-goals

Host rollout or unapproved reap, credential migration, separate liveness monitoring and run owner mutations. The gate can land first with the adapter interface and remain safely blocked for a nonempty inventory until HOST-REJOIN-RUN-AUTHORITY is installed.

## Acceptance

Run both card test suites. The live approval must cover unit execution, any authorized reap and positive placement proof before reporting production readiness.

## Imported design notes

Source `2ff31fbba` retained the DEPLOY-INSTALL-APPLY dependency, distinguished successful sync from actual checkout readback, and excluded the served-leg digest and build-drive changes. The historical one-time return recorded in D-6632 is incident evidence. This revision moves the former embedded claim-release proposal and forwarded epoch binding into the run authority item and carries forward the bounded episode, exact threshold and live D-id requirements.
