# HOST-REJOIN-ONBOARDING

- plan_source: Keeper item `plangraph:HOST-REJOIN-ONBOARDING` (operator digest, D-6615, D-6616, D-6623, D-6624, D-6632 and D-6655, imported design at 2ff31fbba).
- base commit: `e75569ca3`.
- card SHA-256: `829902cdb820ac5189db48f4eaa4b1ab278af733f8c3efa94202b5b7b5502f0f`.
- tree SHA-256: `4a05d48f18793522bbd527f03139161c75ae9d2f0ece8f1b1a62d3c294dfa573`.
- evidence_after_deploy: Capture a held worker and a same-episode success receipt before new placement through each enrolled transport.

## Objective

Hold a returning worker out of placement after an outage exceeding ten minutes until its coordinator records successful onboarding.

## Decision sources

- Resolve aliases through the coordinator registry and use its existing worker store. Measure the outage from the first failed probe through the first successful probe. More than 600 seconds latches rejoining. Exactly 600 seconds and shorter outages retain current recovery. Maintenance holds admission through its declared window. Link recovery still emits its existing alert, with the affected IDs retained for onboarding (`rust/worker-core/src/worker_host.rs::State::advance`, `rust/worker-core/src/worker_host_liveness.rs::Store::observe_liveness`, `rust/pg-spawnd/src/worker_liveness.rs::registry_workers`).
- Start the configured sync unit through the registered transport and obtain its systemd invocation ID. Add `plangraph host-sync rejoin-readback --invocation ID` to read the corresponding private receipt produced by the `host-sync run` worker. Read the producer invocation from systemd's `INVOCATION_ID` environment variable and atomically publish its verified receipt under the worker's private host-sync state, keyed by that invocation. The read command retrieves only the requested receipt. Capture one row per `HostEntry::repos` key with `repo` (registry key), `default_ref` (configured ref), `fetched_tip` and `head` (full object IDs), `before_head` (full object ID), `local_changes` (boolean), and nullable `saved_ref` and `saved_head`. The top-level receipt contains `schema_version: 1`, `host`, `invocation_id` and `checkouts`. Capture local changes before syncing using the sync owner's preservation workflow, including dirty contents in the saved commit. After the successful run, verify the saved ref resolves to the recorded saved head and the checkout head equals the fetched tip. A missing checkout, wrong invocation, or absent preservation proof for local changes blocks. A no-change checkout uses null saved fields. The release readback is a separate binary proof. Also require the approved executable and hook identities. Preserve PR #1502 ownership of rollout and unit installation. Wire this producer into the existing `host-sync run` lifecycle at rebase if that PR lands first (`deploy/systemd/plangraph-host-sync.service`, `rust/plangraph-cli/src/host_sync_release/readback.rs::readback`, `rust/pg-spawnd/src/install_check.rs::execute`).
- Use the adapter wire contract below. Build `run_ids` from the union of coordinator and last remote affected IDs. A missing adapter blocks nonempty inventories. Require exactly one admissible row for each requested ID. Reject extra, duplicate, missing, queued or unresolved rows. This gate does not mutate claims directly (`rust/pg-spawnd/src/worker_liveness.rs::inventory`, `rust/worker-core/src/worker_host_liveness.rs::Observation`, candidate `1e79d9f49`).
- Use the existing approved worktree sweep and require zero remaining eligible stale worktrees, measured disk and RAM above configured floors, and at least one successful configured leg probe. Record every sampled leg and each failed step. Check the registered guest rather than the transport endpoint for a WSL worker (`deploy/systemd/pg-worktree-sweep.service`, `rust/worker-core/src/hosts.rs::HostEntry`, `rust/pg-spawnd/src/worker_liveness.rs::remote`).

### Rejoin adapter wire contract

`PG_REJOIN_RUN_RECONCILER` is a JSON string array of argv elements. Element zero is an absolute executable path from deployment configuration. Require a nonempty array, a nonempty executable and no NUL in any argument. Preserve each argument exactly and invoke directly without shell expansion or whitespace splitting. Read one JSON object on stdin with `schema_version: 1`, `host` (canonical registry ID string), `episode_id` (unsigned 64-bit integer from the worker store) and `run_ids` (array of unique run ID strings). Emit one JSON object on stdout with the same version, host and episode, and `runs` (array). Each row has `run_id` (string), `disposition` (one of `terminal`, `reattached`, `settled_dead`, `unresolved`), `proof_ref` (nonempty opaque string for a durable receipt, null for unresolved) and `reason` (nonempty machine reason for unresolved, null for settled rows). The host and episode are response envelope fields. Require exit zero, one object and exact inventory match. A valid unresolved row still blocks readiness. An adapter transport or parse error leaves the whole request unresolved.

## State and ownership

The existing store owns the phase and a monotonically increasing per-host episode number. Allocate the next number when latching an episode or detecting another outage during rejoin, under the observation lock. Retain `Ready` for the missing-file default and for a serialized legacy record with an explicit ready phase and no outage, misses or maintenance. A present record lacking `phase` deserializes as `Unreachable`. Default new `episode` to null and `rejoin_required` to false. From legacy `outage_since`, missed probes, explicit non-ready phase or maintenance, derive and persist an episode under the store lock before permitting recovery. Preserve the earliest outage timestamp and existing inventory. A legacy non-ready record with no usable timing starts held in `rejoining` and requires the full gate. A known short outage can clear only on a newly observed successful probe after maintenance and after the normal threshold check. A per-host execution lock excludes simultaneous gates while the observation lock remains available to probes. Snapshot episode and affected IDs under the observation lock. Before publishing, reacquire it and compare those fields, maintenance and reachability. Make the attempt durable before publishing ready. On failures and process exit leave rejoining, and retain affected IDs until the successful matching episode is committed. An interrupted success publication may replay the readbacks and idempotent run receipts (`rust/worker-core/src/worker_host.rs::Store`, `rust/worker-core/src/worker_host_liveness.rs::Store::set_maintenance`).

## Call paths

Add coordinator `pg-spawnd rejoin HOST`. Refuse an unmonitored, unreachable, maintenance-held or already-ready host. Check the phase before native automatic selection, explicit/named aliases and forwarding, using the monitor's host ID and state root. Existing package, host-launch and legacy overflow hold readers already look at worker state. Retain those readers. Give a forwarded worker only coordinator-confirmed new placements. The run authority item owns claim binding and its records (`rust/pg-spawnd/src/cli.rs`, `rust/pg-spawnd/src/session/placement.rs::Placement::choose`, `rust/pg-spawnd/src/session/remote.rs::launch`, `rust/worker-core/src/package_placement.rs::refusal`, `rust/worker-core/src/host_launch.rs`, `src/plangraph/spawner/overflow.py::worker_host_refusal`).

## Reuse

Import the episode and gate structure from candidate `1e79d9f49` after checking it against the pinned state store. Keep the existing watchdog outbox, active inventory field and transport checks. Replace the candidate's embedded text-based claim refusal handling with the adapter boundary above (`rust/pg-spawnd/src/worker_liveness.rs`, `rust/worker-core/src/worker_host_liveness.rs`).

## Tests

- `host_sync_rejoin_readback_binds_every_checkout_to_the_invocation` drives `host-sync run` and `rejoin-readback` through a synthetic multi-checkout registry. Verify missing local-change preservation and a stale invocation both refuse.
- `outage_over_ten_minutes_holds_through_healthy_probe` drives the real store against short, exact-boundary, long and declared maintenance episodes and verifies retained inventory.
- `rejoin_refuses_unsettled_run_and_lifts_only_matching_hold` drives the binary over fixture SSH/WSL for missing sync proof, stale install, stale worktree, failed floor, failed leg, absent or duplicated run proof, successful retry and a new outage during final publication.
- `rejoin_blocks_named_automatic_and_forwarded_placement` exercises normal launch preflight with aliases and checks no command is forwarded while held.

## Non-goals

Host rollout or unapproved reap, credential migration, separate liveness monitoring and run owner mutations. The gate can land first with the adapter interface and remain safely blocked for a nonempty inventory until HOST-REJOIN-RUN-AUTHORITY is installed.

## Acceptance

Run both card test suites. The live approval must cover unit execution, any authorized reap and positive placement proof before reporting production readiness.

## Imported design notes

Source `2ff31fbba` retained the DEPLOY-INSTALL-APPLY dependency, distinguished successful sync from actual checkout readback, and excluded the served-leg digest and build-drive changes. The historical one-time return recorded in D-6632 is incident evidence. This revision moves the former embedded claim-release proposal and forwarded epoch binding into the run authority item and carries forward the bounded episode, exact threshold and live D-id requirements.

## Review r1 muse

SOURCE. The spec now separates release and checkout proofs and identifies the checkout receipt producer. PATH. Both rejoin specs carry the same version-one wire contract. STATE. Missing and legacy state have explicit recovery rules.
