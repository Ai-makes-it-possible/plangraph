# HOST-REJOIN-ONBOARDING-RUNS-LIVE

- plan_source — Supplied keeper digest for `plangraph:HOST-REJOIN-ONBOARDING-RUNS-LIVE`. Router decisions checked in the data ledger at `fd59ea8b`.
- base commit — `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256 — `623b9c79aa051514c0ecc43c5ee5222696cbfd46fe78189cc8ee036da09e527f`.
- tree SHA-256 — `3da78f403548d94179bc6f39838d806541f41dd2fcbc951e7fc879866874ea67`.
- evidence_after_deploy — Attach the authorized outage-episode receipt, per-attempt reports, host sweep and served-leg results, and placement readback.

## Objective

Complete the returning worker's onboarding by collecting finished-run results, reattaching live attempts and recording the worker's real sweep and served-leg results.

## Decision sources

- Rule 7.1 (D-6615 and D-6632) requires one verified onboarding gate before placement after disconnection. This base detects worker outages and maintenance but has no `rejoin HOST` verb. `rust/worker-core/src/worker_host.rs::State::advance` can restore Ready when reachability returns and the maintenance window ends. The batch155 reference at `1e79d9f49` carries the earlier gate. Coordinate the gate extraction from that lane under D-7266. Land the gate first or include it atomically with this slice. Do not rely on a second onboarding path.
- The coordinator's persisted outage episode and affected run set select the attempts. Bind proof to the registry's canonical host identity, run ID, attempt and process identity. An authenticated terminal record may settle a matching finished attempt. A verified live scope or job may attach the matching attempt. Positive owner-death evidence may settle a dead attempt. Missing or conflicting proof leaves it unresolved and the host held. Use the lifecycle evidence checks in `rust/pg-spawnd/src/reconcile_serve.rs`, `rust/pg-spawnd/src/reconcile_job.rs` and `rust/pg-spawnd/src/reconcile_attach.rs::attach`.
- Probe applicability comes from the returning host's installed registry. Use the existing `HostEntry.env` projection for `PG_REJOIN_LEG_PROBES` populated from the served assignments by the site registry owner. Interpret that setting as a typed list of named probes for Codex readiness, Claude and agy, bound to the repo, account and transport on that entry. Use an explicit empty list only when the registry declares no served leg. Missing, invalid or unsupported configuration for a serving host blocks Ready (`rust/worker-core/src/hosts.rs::HostEntry`, `rust/pg-spawnd/src/worker_liveness.rs::remote`).

## State and ownership

- Hold placement across link recovery until one successful commit of the same outage episode's receipt. Serialize the gate with the host state lock and use its episode as a fence. Recheck it when publishing the result so a stale rejoin cannot clear a newer outage. Legacy state loads conservatively from currently unresolved inventory. Persist per-attempt progress before external calls and reread exact run and attempt under their normal locks before applying a transition. If a run finishes while a live attach is in progress, process the terminal evidence through normal completion.
- For a finished run, retrieve its exact result through the worker's existing `pg-spawnd result` door and queue the completion keyed by run, attempt and recipient. The base native finish path does not deliver all legacy completions (`rust/pg-spawnd/src/runs.rs:1`, `rust/pg-spawnd/src/cli.rs:117`). Share one Rust completion entry between rejoin and native reconciliation. Preserve the recipient, idempotency, and retry contract of `src/plangraph/spawner/runner.py::retry_completions` for existing records. A terminal record with an outstanding report must still reach the queue. Retry after crashes before and after settlement and preserve terminal evidence until acknowledgement. For live runs, dispatch reconciliation on the worker hosting the process and require its attachment receipt with the same run and attempt. Reuse guarded dead-run release and readback for the exact claim epoch and lane. See `rust/pg-spawnd/src/reconcile_serve.rs`, `rust/pg-spawnd/src/reconcile_attach_record.rs`, and `rust/pg-spawnd/src/reconcile_watch.rs`.
- Bind sweep evidence to this invocation of the existing worktree-sweep unit. At base the unit calls `--reap` without approval. It reports candidates and cannot apply cleanup (`deploy/systemd/pg-worktree-sweep.service:7`, `rust/worker-core/src/bin/pg-worktree-sweep.rs::run_reaper`). Expose a structured receipt keyed by the systemd invocation ID, with mode, candidate count and applied deletion count computed by the reaper. The deployed report mode reports measured zero applied deletions. An already-approved apply reports only successful deletions, separately from quarantine moves. Publish a success receipt only after a complete run. Missing, stale or partial receipts hold the gate. Preserve human-readable output and approval authority.

## Call paths

Restore the batch155 Rust `pg-spawnd rejoin HOST` dispatch and worker inventory path on the current liveness implementation. Retain the batch155 checkout, install, unit and disk proofs. The same coordinator gate then reconciles each recorded run, verifies the sweep receipt, and collects a bounded structured result for every required leg over that worker's configured transport. Use a finite deadline and retain receipts for completed steps if an unrelated check times out. Ordinary liveness ticks and named placements read the same hold. Run result/report delivery and attach continue through the ordinary lifecycle on retries and daemon restart (`rust/pg-spawnd/src/worker_liveness.rs`, `rust/pg-spawnd/src/host_policy.rs::named_spawn_refusal`, `rust/worker-core/src/worker_host.rs::placement_refusal`).

## Reuse

Use the existing rejoin design and adapters from batch155 as source, the current host command transport and readiness probe, the run and attempt locks, and the existing reconcile completion and watch paths. Keep the worktree removal predicate and pin protections. Derive sweep counts where removal succeeds rather than parsing an uncorrelated journal tail.

## Tests

- `rejoin_settles_finished_attempts_with_exactly_one_report_after_retry` drives the CLI and restarts after terminal persistence and before report acknowledgement. Assert the valid result is collected once, no duplicate releases occur, and the old episode cannot clear a new hold.
- `rejoin_reattaches_verified_live_attempt_and_holds_ambiguous_evidence` drives the same CLI, checking actual watcher registration, attempt identity, continued liveness and eventual normal completion. Include PID reuse, a stale row and unavailable host evidence. Verify a genuinely dead attempt releases only its own claim.
- `rejoin_uses_invocation_sweep_count_and_probes_each_served_leg_remotely` uses separate coordinator and worker transports and checks nonzero and measured zero sweeps, a stale sweep receipt, missing required configuration, one failed probe and healthy recovery on retry. Assert placement remains held until the complete successful gate. The base contains liveness checks without the rejoin CLI or these receipts.

## Non-goals

Keep checkout sync, install, cleanup permissions and provider routing policies under their existing owners. This slice does not authorize a live disconnect, cleanup or host config edit.

## Acceptance

Run the worker-liveness and rejoin integration targets and the sweep receipt tests in worker-core. Coordinate shared native dispatch and run completion edits with the cost gate lane and retain both entry contracts. Under a scoped live GO, attach an episode receipt with settlement, result delivery, watcher attachment, actual sweep count, per-leg host results and placement readback. An unmerged gate prerequisite or missing registry served-leg assignments hold live acceptance.
