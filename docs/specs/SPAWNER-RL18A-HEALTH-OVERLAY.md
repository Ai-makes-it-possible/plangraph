# Apply provider health to admitted spawner plans

plan_source: Keeper digest for plangraph:SPAWNER-RL18A-HEALTH-OVERLAY. Spawner reliability design rev 3.10, sections 3, 4.3, 7.1 RL18a and 7.2. Implementation reference 38ed3edeb.
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: fe275b36324f3c6d93e4a661d349a25417125f8eb1e41200f3962a31daf55f96
tree SHA-256: 7265507fcc799793506ceb399ff9202a165101ad2b845524a46b73231a5aef91
evidence_after_deploy: Before a separately approved activation, record at least 24 hours of shadow decisions, review the drop/order invariants, verify RL18b is merged and route_gate is on, and retain the activation and rollback receipts.

## Objective

Read fresh OmniRoute provider state and apply existing leg health to the Rust spawner's admitted automatic route plans under the shared health switch.

## Decision sources

- RL18a reads the configured OmniRoute management health endpoint through the Rust daemon. Use the typed `circuitBreakers` and shared `windows` collections from the accepted design and the fixture contract at `38ed3edeb`. Scope breakers to their catalog route or leg identity and quota windows to their declared model members within the gateway. A matching display name from another gateway or a direct harness cannot acquire that state. Use the stable leg ID, route/provider and tier supplied by the adapter/catalog (`src/plangraph/planner/routing.py::SpawnPlan.to_dict`, `src/plangraph/planner/legs.py:35`). The post-policy adapter plan bounds eligibility.
- Use `rust/worker-core/src/health_until.rs::fold_with_provider` for observation precedence, expiry and probe settlement, and `rust/worker-core/src/health_family.rs::{family_floor,order_legs}` for the heuristic family floor and health rank. Never drop a folded CLOSED, DEGRADED or HALF_OPEN entry. Hard OPEN facts can remove the final candidate. Preserve adapter tier order, including the placement of same-tier entries relative to other tiers. Reorder only the positions occupied by that tier. An all-OPEN result is unavailability with typed per-leg causes, not a retry of an OPEN leg.
- D-6530 and D-6531 carry the Rust executor ordering. D-3676 and D-7207 require Rust, and current repository landing rules use main and the queue under D-7266. The design's RL18a/RL18b shared switch and RL21 activation prerequisites remain. Ship off by default. Existing switch lookup precedent is `rust/pg-spawnd/src/leg_ref.rs::mode` and `evidence.rs::enabled`. Use the same file and parsing discipline. Missing/invalid mode is off. Explicit on without route_gate on produces a refusal of that setting with a structured reason and serves the off plan.

## State and ownership

One reader per configured gateway in the Rust process owns a synchronized, bounded cache. Start one read per gateway per 60-second monotonic interval, including failed attempts. Record provider change time when usable; otherwise retain the first wall-clock observation of the same state and normalized deadline. An unchanged relative countdown maps to the same deadline within the provider's rounding precision. A changed value or a cleared then re-opened episode starts a new observation. Anchor a no-time episode at first observation and let the existing fold supply its one 24-hour expiry. Use the response Date for converting absolute provider reset time; a missing or invalid Date makes an absolute value unusable. Relative retry time uses the receipt anchor. Keep the raw converted time and the fold's existing precedence, with no 24-hour clamp on OmniRoute values. Re-evaluate the fold against now for every plan, including cache hits.

A valid empty observation clears the overlay for that gateway. An unavailable, malformed or stale refresh supplies no provider state. A snapshot becomes stale at the 60-second cache horizon. Retain the last episode identity across a fetch error only to preserve its first observation if the same value returns. Recovery starts with no usable provider result. Persistent episode reconstruction and parked/stale observation rows belong to RL18b. Bound HTTP time and response bytes, disable redirects, and reuse the configured management authority and credential file. Never emit the response body's sensitive fields. Only the existing evidence store owns the outcome rows.

In off mode return the incoming adapter plan untouched and make no provider request. Shadow computes the same candidate order and exclusions as on, returns the incoming plan, and emits one structured diagnostic with role, per-leg typed causes, ordered IDs, and `would_reorder`/`would_drop`. On applies those changes and reports actual drops. Missing provider data still allows evidence-backed health; if the evidence store cannot be read, use provider-only health, emit the failure cause and retain adapter eligibility where no usable facts exist.

## Call paths

- At `rust/pg-spawnd/src/placement.rs::route`, invoke the overlay after catalog/role/placement and existing review demotion. Apply it for Rust MCP route and each automatic spawn or replan using that route, including smart-seat replanning. Codes for explicit named-leg override, policy refusals and native routing which bypasses the adapter remain separate. RL20 owns override admission and RL21 owns single-flight probes. The Python adapter stays an input to this Rust route; the compatibility front gains no second implementation.
- Rebuild `legs` and `first_leg` from surviving admitted IDs, and prune any group/candidate/seat lists that the launch path can consume. Preserve review allocation authority (`rust/pg-spawnd/src/spawn.rs:325–364`, `seat_fallback.rs::seat_plans`, `review_part_families.rs::dispatch`). A removed selected seat cannot launch through a stale copy or retain its coverage. Preserve selected survivors and their actual coverage. If a required seat has no viable selected leg, use the existing typed unavailable/refusal path; RL18a cannot assign fresh review credit. Preserve unknown plan fields and the ordering of unrelated metadata. An all-OPEN plan yields the same typed availability refusal at the shared Rust route boundary for preview and spawn, before any child or seat hold. Shadow includes the empty candidate projection in its diagnostic while returning the adapter result.
- Parse provider timestamps via `rust/worker-core/src/reset.rs::{capture,http_date}`; expose the existing conversion helper there for the gateway absolute representation if needed. Use the exact state/endpoint parsing and family-floor tests at this base. Keep the split between REST input, pure plan overlay, and caller wiring. Add one production-route test through the MCP fixture using a real loopback response and fake adapter.

## Reuse

Reuse the `ureq` 3 dependency version already locked for `rust/plangraph-cli/Cargo.toml`, the RL17 evidence reader plus `rust/pg-spawnd/src/health_report_rows.rs::corrected` for reconciliation, and the existing route/family fold. Use the provider-reader and switch structure from `38ed3edeb` where applicable. Correct its all-OPEN fallback and ensure a no-time observation does not acquire a fresh 24-hour deadline on a repeated read.

## Tests

- `health_reader_anchors_provider_observations_and_expires_cache` drives the production reader with controlled Date/clock, no-time and Date-less inputs, changed and unchanged relative/absolute deadlines, clear and re-open, HTTP refusal, malformed JSON and gateway isolation. Verify a reset three days out stays three days out and the cache single-flights concurrent reads. At expiry test HALF_OPEN immediately with no HTTP call.
- `route_health_switch_preserves_adapter_or_applies_exact_projection` drives Rust route and spawn for off, shadow, invalid activation and on. Compare exact route output in off and shadow, including the existing non-health route transformations. Assert mixed tiers retain cross-tier positions, OPEN candidates vanish from all launch arrays, healthy members of a family survive, and a shared window affects only its members. Exercise a selected review seat, a stale peer, an all-OPEN plan and a trusted named override. Require zero launch on an unavailable automatic plan and verify no read in off mode.
- `route_health_folds_existing_evidence_before_dropping` drives an adapter fixture with fresh provider state and recorded RL17 rows. Verify fresher one-shot precedence, a tie to the one-shot row, family-floor preservation, immediate clearing of an overlay-only OPEN, and correct ignore behavior on refresh failure. The base route has no RL18a projection.

## Non-goals

RL18b owns parked/stale evidence and durable episode reconstruction. RL20, RL21 and RL24 own override, probe-slot and substitution policy. This slice requires no live enablement, routing registry edit, or Python change.

## Acceptance

Run `cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --lib --test route_health_overlay`. Verify off and shadow preserve the incoming plan, on changes only authorized plan fields, and activation refuses before RL21. Any live activation follows the design's section 7.2 conditions and authorized rollout, with off as rollback.
