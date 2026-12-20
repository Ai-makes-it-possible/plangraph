# ADMISSION-REFUSES-HOST-NOT-ON-ACTIVATED-RELEASE

- plan_source. Supplied keeper digest for `plangraph:ADMISSION-REFUSES-HOST-NOT-ON-ACTIVATED-RELEASE`.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `e1aca8592615fb03debf889b4b45c3fc25415ed4b017684918c30641e56a56fd`.
- tree SHA-256. `0b76338a713e960c49a886a258ebb2a023c952d8ecb56276071c3c583d712f6f`.
- evidence_after_deploy. Attach one generation-bound shadow report with zero false refusals, explicit sample counts, and an authorized pilot trace showing a stale process refused and a restarted process admitted.

## Objective

Refuse placement when a pilot host's verified release receipt or running service generation differs from the fleet's activated generation.

## Decision sources

Router rules 3.97 (D-6962) and 3.98 (D-6965) authorize registry synchronization. At the pinned base, `rust/plangraph-cli/src/deploy_manifest/stamp.rs::ReleaseReceipt` schema 2 supplies `build_head`, `activated_head`, `rust_tree` and `binaries`. Define the implementation interface now as receipt schema 3 with two additional required lowercase SHA-256 fields, `registry_seed_sha256` and `route_sha256`. Reuse the verified registry seed and rendered route artifact inputs from RELEASE-RECEIPT-CARRIES-REGISTRY-SEED-AND-ROUTE-DIGESTS. If that prerequisite delivers the receipt serialization, integrate its fields into this single schema and keep one writer. Use the same tuple in the receipt, activation marker and process witness: `activated_head`, `rust_tree`, `registry_seed_sha256`, `route_sha256`. Schema 2 remains readable for installed-artifact checks but cannot attest that tuple. Reused binaries may predate `activated_head` when release inputs match and process reload is verified.

## State and ownership

The authorized rollout controller publishes `Config::shared()/activated-generation.json` with `schema: 1`, `repository`, the `generation` tuple, and `activated_at` in Unix seconds. Follow `rollout.rs::receipt_path` and `rollout_markers.rs::record_failure` for repository isolation and atomic publication under the shared rollout lock. Only the controller updates this file after verified activation. A failed activation leaves the previous marker. Recovery can repeat publication for the same completed activation, and authorized rollback publishes the previously verified identity through the same writer. Configure admission readers with `PG_RELEASE_ADMISSION_STATE` pointing at that same repository-scoped directory. The rollout config uses `release_admission_pilot_host`, an optional single canonical registry ID. Distribute that value as `PG_RELEASE_ADMISSION_PILOT_HOST` to admission consumers. An absent value selects shadow for all hosts. Once a pilot is configured, an unavailable or malformed marker or observation yields a refusal for that pilot. Pin the marker once per decision and reject a verdict from a different generation.

Each long-lived admission-serving process reports the tuple captured at startup or verified reload, its loaded artifact identity, process-instance identity and sample time. The process still reports that tuple after disk content advances. A supervisor can attest a compatibility child only with a pinned immutable launch bundle and live instance identity. Read receipt, membership and process witnesses under the existing fleet deadline.

The Rust collector owns `release-admission/hosts/<host>.json` under the spawner state root. The private atomic schema-1 record contains `host`, `observed_at`, `expected_generation`, nullable `receipt_generation`, `process_generations` keyed by required service, and `verdict` and `reason`. Require an age of at most 300 seconds and reject future timestamps. Keep matching, stale-process and missing-evidence controls in the separate controller-owned `Config::shared()/release-admission/shadow/<host>.jsonl`. Each row includes the complete observation, `sample_id`, `would_refuse` and independently verified `expected_refusal`. Serialize append through the shared lock. Enable enforcement only for the configured pilot and a matching generation covered by those controls, with each required service witnessed and zero mismatches. Until those controls are complete, publish a valid shadow verdict for the known generation. Clearing the pilot config returns that host to shadow. The lifecycle owners retain responsibility for running jobs.

## Call paths

Collect through `host_sync_release/fleet.rs::read` plus process endpoint readback. A Rust post-sampling step in `deploy/host-ready/host-ready.service` projects `ok=false` into the legacy readiness row for enforced refusals and retains the original freshness time. This is the Python compatibility contract. `src/plangraph/spawner/overflow.py::ready_records` only copies whitelisted fields, so detailed refusal evidence comes from the Rust verdict consumer. Target native launch, MCP dispatch and feeder capacity return `host_out_of_sync` with expected, receipt and service generations plus the reason. Recheck the authoritative verdict for named hosts and before the feeder claims work. Keep remote retries eligible for another ready host and retain the original refusal in Rust diagnostics. An interrupted legacy refresh cannot override an enforced Rust refusal.

## Reuse

Reuse host-sync activation/recovery, verified release receipts, `host_sync_release::fleet::read`, host aliases and the health/readiness deadline. Follow `rust/worker-core/src/worker_host.rs::Store` and `src/plangraph/spawner/overflow.py::apply_worker_refusals` for the Rust-published private per-host projection pattern used by `worker-hosts/<host>.json`. Put release verdicts in the separate directory above and use the same private atomic writer. Implement the comparison once in worker-core.

## Tests

Drive host-sync readback plus native CLI/MCP dispatch and feeder planning with two caller checkouts. `activated_release_rejects_old_process_with_new_receipt` retains an old running instance while installing the new receipt. `activated_release_accepts_reused_binaries_after_verified_reload` covers matching release inputs and an earlier build head. `release_pilot_uses_same_decision_as_shadow` covers missing, stale, malformed and future evidence, a failed activation, rollback and shadow-to-pilot transition. Verify that a scheduled refresh projects refusal, an interrupted projection cannot authorize a target launch, and the feeder does not claim.

## Non-goals

A fleet-wide hard switch, comparing against local Git HEAD, changing model route order, or rewriting the full Python readiness stack.

## Acceptance

Run the card checks and confirm the named release and placement fixtures execute. Verify the process before and after installing the same activated generation on the pilot. Preserve the shadow report, pilot authorization, exact observed and expected generations, and the fallback result.
