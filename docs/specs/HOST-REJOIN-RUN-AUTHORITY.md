# HOST-REJOIN-RUN-AUTHORITY

- plan_source: Keeper item `plangraph:HOST-REJOIN-RUN-AUTHORITY` (Keeper digest and HOST-REJOIN-ONBOARDING adapter boundary).
- base commit: `e75569ca3`.
- card SHA-256: `b805023b500a18cc875ed1b44bcc8621dfe9ac267b607fc6157ced33ef3be0fa`.
- tree SHA-256: `c8cc23aef97345d78a400d840adf49b568c3fb6e6e56bbfcc3a954856f90b065`.
- evidence_after_deploy: Capture a live reattachment, a terminal collection and a dead run settled against its original epoch through the installed rejoin adapter, then replay the same inventory.

## Objective

Settle every affected run using its proven run, Keeper claim and lane ownership before rejoin accepts its receipt.

## Decision sources

The digest describes a later interface than the pinned base. At `e75569ca3` worker inventory lists IDs and startup recovery processes records. It supplies no configured run adapter. HOST-REJOIN-ONBOARDING provides the gate and publishes its contract in `docs/host-tools.md`. The historical rejoin candidate `1e79d9f49` documents terminal, live, dead and unresolved distinctions. Use the onboarding item as the dependency for the integrated entry point (`rust/pg-spawnd/src/worker_liveness.rs::inventory`, `rust/pg-spawnd/src/external_run.rs::recover`).

Select the existing owner from destination records and supervisor membership, including native runs and registered fleet sessions. Match canonical host, run ID, boot and process/group identity or the owner roster binding, and the exact lane identity. A receipt carries schema version, episode, host, run ID, disposition and proof reference. Native group death requires `GroupLiveness::group_state` to return `Gone` or `Empty` for the exact persisted cgroup or Job Object identity. `Live`, `Unknown` and no recorded group are unresolved. Use `reconcile_scope_proof` only for the existing pre-execution question of whether a scope was ever created. Scope noncreation alone cannot settle an affected run with possible execution. Fleet absence, a dead launcher, a missing process snapshot or a boot change alone leaves the run unresolved. Read a terminal disposition from durable owner state. Reattach the same live execution through the owner supervisor and require acknowledgement of adoption. For dead executions with a claim, require the recorded project item and epoch and conditional release through Keeper. A terminal owner receipt that already records release satisfies that phase (`rust/pg-spawnd/src/external_run.rs::fleet_outcome`, `rust/pg-spawnd/src/reconcile_scope_proof.rs`, `rust/worker-core/src/slots/liveness.rs`, `src/plangraph/keeper/store_verbs.py::release`).

### Rejoin adapter wire contract

`PG_REJOIN_RUN_RECONCILER` is a JSON string array of argv elements. Element zero is an absolute executable path from deployment configuration. Require a nonempty array, a nonempty executable and no NUL in any argument. Preserve each argument exactly and invoke directly without shell expansion or whitespace splitting. Read one JSON object on stdin with `schema_version: 1`, `host` (canonical registry ID string), `episode_id` (unsigned 64-bit integer from the worker store) and `run_ids` (array of unique run ID strings). Emit one JSON object on stdout with the same version, host and episode, and `runs` (array). Each row has `run_id` (string), `disposition` (one of `terminal`, `reattached`, `settled_dead`, `unresolved`), `proof_ref` (nonempty opaque string for a durable receipt, null for unresolved) and `reason` (nonempty machine reason for unresolved, null for settled rows). The host and episode are response envelope fields. Require exit zero, one object and exact inventory match. A valid unresolved row still blocks readiness. An adapter transport or parse error leaves the whole request unresolved.

## State and ownership

Journal progress under the existing private coordinator state, keyed by host, episode and run with a per-run lock. Pin the authority tuple before side effects. Preserve terminal exit code and result reference. For dead runs record group-death evidence, then claim-settlement receipt, then exact lane release receipt. An online, authenticated item read may certify a newer epoch or an already-open unclaimed original epoch after a lost reply. A transport failure, snapshot, mismatching key or same-epoch claim remains unresolved. Release the lane only if its owner tuple still equals the pinned run; a replacement lane receives no mutation. Replays verify already durable phases and resume the first incomplete one. Partial success is returned for the current inventory only and leaves the gate held. Retain an administrator-visible reason for legacy records missing proof (`rust/pg-spawnd/src/native_batch_services.rs::release`, `rust/pg-spawnd/src/lane_guard.rs`).

## Call paths

HOST-REJOIN-ONBOARDING must land the shared version-one types in `rust/worker-core/src/worker_host_rejoin_wire.rs`. Import those types. Provide local and forwarded registration with the same structured verified item, epoch and lane binding. Pass only the existing Keeper-validated claim epoch through remote launch. Coordinator `rejoin-runs` reads one gate request and emits one matching response, using destination transport and the normal supervisor and Keeper clients. It refuses caller-supplied proof in lieu of owner readback. Failed runs prevent readiness under the gate contract. Use configured authority and bounded calls (`rust/pg-spawnd/src/session/external_run.rs::register`, `rust/pg-spawnd/src/session/remote.rs::send`, `rust/pg-spawnd/src/reconcile_attach.rs`).

## Reuse

Reuse the supervisor reconcile and attachment paths and the native batch release/online-read logic. Keep one lane ownership source and one group-death predicate per existing owner.

## Tests

- `rejoin_runs_recovers_terminal_and_reattaches_existing_live_run` drives the adapter with native and forwarded owner records. Assert terminal result stability and single reattachment across retry.
- `rejoin_runs_releases_only_exact_dead_claim_and_lane` drives positive group-death proof, live descendants, missing epoch, old claim with newer replacement, mismatched lane, and a dead launcher with a live fleet session.
- `rejoin_runs_resumes_after_release_reply_loss_and_partial_inventory` interrupts after Keeper commit and before lane settlement. Replays must produce one release, preserve unrelated owners and refuse transport and offline fallback receipts.

## Non-goals

New supervision, forced cancellation, inferring ownership of legacy runs and host admission policy.

## Acceptance

Run the card test through the CLI fixture, including an onboarding request with a mixed inventory and a partial failure. The held-out check exercises the underlying Keeper release semantics.

## Review r1 muse

SOURCE. Native death uses Gone or Empty group state. Scope proof is limited to pre-execution provenance. PATH. The response fixes disposition strings, the schema version, and the proof-reference type in both specs.
