# REVIEW-MAX-LEGS-MUSE-EMBER-AND-SUBQ

- plan_source. Supplied item `plangraph:REVIEW-MAX-LEGS-MUSE-EMBER-AND-SUBQ`, owner words D-7358 and D-7360 (2026-12-21), relayed in the spec brief.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`.
- card SHA-256. `e8423bd6f140e2d6f14f46a2a02d717a7499fbfb815c634fc1a8431ff19df861`.
- tree SHA-256. `21a279a743893770b8c6f53af389adeb51c14e1c47f1d0d8032b8478f74af5a4`.
- evidence_after_deploy. Record a sanitized route and dispatch trace from the configured runtime, including the exact served model and effort where observed and a reentry at the booked reset.

## Objective

Select and dispatch review seats through the spawner using the owner-ordered roster and reset-aware admission.

## Decision sources

- The supplied D-7358 and D-7360 brief fixes the order among eligible seats: agy `gemini-helium-high`, OpenCode `muse-ember-1.1` at max, then `claude-sonnet-5-5` at high. Only the spawner route supplies seats. Remove deprecated Hydrogen from this review route. The key includes SUBQ. The supplied roster is the source of the order and contains three entries.
- The base catalog records Hydrogen, the free Muse variant, and the Sonnet high model. These rows do not establish Helium availability, Muse max or an alias between Muse variants. Resolve the configured backend identity, effort, model family, window and tool admission using the registry and harness capability evidence. Keep catalog declarations for any separate consumers (`catalog/ai-registry.json:585`, `catalog/ai-registry.json:1722`, `catalog/ai-registry.json:1751`, `catalog/ai-registry.json:4134`).
- **Q1. Which OpenCode Muse provider serves the stated model and max variant?** Options are the existing OpenCode Go provider if discovery confirms both, or a separately approved OpenCode provider with equivalent verified capability. Default to discovery on the existing provider, keeping the leg unavailable until the exact model and effort are verified.
- **Q2. Which Sonnet high harness owns the third slot?** Options are the native Claude CLI or the agy Sonnet route if it can meet the same admission, quota and evidence requirements. Default to native Claude CLI because the base already supports that selector and a distinct quota domain is valuable. Keep one canonical Sonnet slot (`rust/pg-spawnd/src/review_route.rs::eligible`, `rust/pg-spawnd/src/cli_review.rs:349`).

## State and ownership

Use the existing limit store and exact provider/model, account and combo scope, including documented provider-wide scope where applicable. The timeout boundary is now greater than or equal to the booked reset. Recompute at route and launch admission, including fallback. An expired 429 remains available for diagnosis and contributes no current rate-limit hold. An independent active booking, operator stop, missing capability or exclusion still applies. Read-only route discovery changes no quota state. Preserve current handling of unknown resets and genuine new bookings (`docs/spawner-leg-state.md:14`, `docs/spawner-leg-state.md:29`, `docs/spawner-leg-state.md:36`, `docs/spawner-leg-state.md:171`, `docs/spawner-leg-state.md:189`).

## Call paths

Make `placement::route` the authority for review route output, slot picks and fallbacks. Apply capability, capacity, risk and distinct-family gates before taking seats in roster order. Synchronize first leg, selected seats, coverage and fallbacks from that same result. Native and legacy-backed dispatch pass requests to that authority, including automatic replacement, and never derive seats from a client-side list. Existing pin/selector inputs cannot add an out-of-route seat. Historical health stays observable without reordering eligible seats away from the specified order. Preserve non-review routing and capacity/joins (`rust/pg-spawnd/src/placement.rs::route`, `rust/pg-spawnd/src/review_health.rs::demote`, `rust/worker-core/src/review_part_client.rs::supervisor_review_route`, `rust/plangraph-cli/src/review_dispatch.rs::spawn_one_seat`).

## Reuse

Reuse registry records, load/admission gates, the supervisor route request and review retry path. Keep Python review priorities out of authoritative picks by routing review at the Rust spawner boundary. Keep quota evidence parsing and active-window lookup shared with existing state readers (`src/plangraph/planner/legs.py:249`, `src/plangraph/planner/seats.py:16`, `rust/pg-spawnd/src/review_retry.rs::next`, `docs/spawner-leg-state.md:56`).

## Tests

- `review_roster_has_only_owner_order` drives route and slot dispatch with a controlled catalog. Assert exact names and effort and no deprecated or additional candidate. Exercise unavailable capability, strict two-family and writer-family exclusion in the same route.
- `booked_429_reenters_owner_order_at_reset` drives route, launch admission and fallback before, exactly at, and after a booked reset without deleting the row. A separate active booking still excludes the leg, and another account is unaffected.
- `native_and_cli_review_use_same_route` drives the two consumer paths and compares final selections. A stale client plan or explicit disallowed pin cannot select an extra leg. These tests distinguish the base's selector allowlist, independent ordering, and fallback projections.

## Non-goals

Provider probing during spec work, additional review legs, changes to writer ordering, and treating route selection as witnessed completion.

## Acceptance

Run the card check. Deployment reports the effective selection, sources for observed identities and effort, and timed recovery for each supported quota domain.
