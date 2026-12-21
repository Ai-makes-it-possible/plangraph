# USAGE-LIMIT-EVIDENCE-NEVER-OLDER-THAN-6-HOURS

- plan_source. Supplied sb7 order of 2026-12-21, `plangraph:USAGE-LIMIT-EVIDENCE-NEVER-OLDER-THAN-6-HOURS`.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`
- card SHA-256. `4982cc7d5fc6742330a0cf2cee2b68dad0924d40c2db69f2da4c4a00f64d3dbf`
- tree SHA-256. `4ee057936ae2dc33abdec65a753414df7ad6ec89b94d9c099a7490c4f63b06ad`
- evidence_after_deploy. Verify the effective deployed consumers against 7-hour-old evidence, a valid recent measuring receipt, and the remeasured or removed OpenCode catalog cap.

## Objective

Require fresh dated usage-limit and capacity measurements for routing, admission and seat decisions.

## Decision sources

The supplied December 15 owner order caps age at six hours. Use the measurement clock, not import, retry or copy time. `src/plangraph/routing_support/liveness.py::unavailable` and `::require_available` identify legacy route consumers. `rust/plangraph-cli/src/feeder/quota.rs::windows` already filters feeder snapshots by an allocated age. `catalog/ai-registry.json:2025` and `catalog/ai-registry.schema.json:636` describe the undated free concurrency cap. `docs/site-scripts-inventory.md:53` describes the quota-facts publisher and its planned Rust port. Enforce max configured age at or below six hours, allowing tighter owner limits.

## State and ownership

Every limit observation carries measured_at in UTC, stable source identity, scope, value and expiry/reset where available. Never synthesize freshness from a read, replay or future reset. Missing, future, malformed and expired observations become unknown. Preserve historical rows for diagnosis. The effective reader requests a probe through the existing owner once per scoped refresh and uses only a new valid result. A missing probe or failed request preserves unknown and a named reason. Never convert unknown to observed capacity.

## Call paths

Apply one Rust age predicate to the leg-state and quota ingress readers, native feeder decision and per-seat/receiving-host recheck. Ask the existing probe owner on stale input and apply the configured fallback/refusal policy with explicit unknown evidence. Carry measurement dates through publication without refreshing timestamps. Run the catalog check in the existing required Rust policy gate. Reject undated limits and dated limits older than their maximum with no valid probe source. Recheck at decision time even if a catalog entry has a probe source. The acceptance review must enumerate all active direct Python readers and attest retirement or the approved bridge before calling rollout complete.

## Reuse

Reuse `rust/plangraph-cli/src/feeder/quota.rs::stamp_ns` semantics, the quota-window identity and current probe/fallthrough disposition. Keep legacy SQLite and publication schemas readable while migrating evidence and caller ownership.

## Tests

`usage_limits_reject_expired_future_and_undated_evidence` covers the 7-hour regression, exact six-hour boundary and shorter configured TTL. `stale_capacity_probes_and_cannot_admit_or_exclude_on_old_value` exercises route, receiving admission, and seat paths. `catalog_limits_require_dates_and_viable_probe_sources` drives the protected policy command with planted new and expired entries. The base policy accepts the undated catalog entry and lacks the end-to-end guard.

## Non-goals

Keep outage reasons separate from measured quota, and keep quota values scoped to the correct account, host or provider. No Python implementation changes in this slice.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-policy --test catalog_limits && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test usage_evidence`. Verify that all named fixtures are selected and compare the recorded live evidence to the pinned inputs where required. Resolve the open questions that affect implementation or live acceptance before enabling the corresponding behavior.

## Open questions

- Should the old provider cap be removed or remeasured with a valid probe source? Default proposed is remove it if the owner cannot produce a current reproducible measurement.
- Which native wrapper or complete reader port will retire the direct legacy decision paths and the external quota publisher? Choose an approved shared Rust integration or sequence behind the owner’s existing ports and revise the card. Default proposed is keep activation pending complete live caller coverage.
- What existing fallback applies when a configured probe has no result? Use each owner’s existing unknown disposition or a newly approved shared disposition. Default proposed is preserve existing unknown handling with the stale value excluded.
