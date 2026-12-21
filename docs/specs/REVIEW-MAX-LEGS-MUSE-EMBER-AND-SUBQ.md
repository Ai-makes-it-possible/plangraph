# REVIEW-MAX-LEGS-MUSE-EMBER-AND-SUBQ

- plan_source. Supplied item `plangraph:REVIEW-MAX-LEGS-MUSE-EMBER-AND-SUBQ`, owner words D-7358 and D-7360 (2026-12-21), relayed in the spec brief.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`.
- card SHA-256. `8ea5cf5741e30e896b5a3c932bfa5a45b290b6052d2081bd0463c7d139187e4c`.
- tree SHA-256. `299725653304dfa7d86df2e8c4091ede616614e975de1699e73baa1a7cf4d0f0`.
- evidence_after_deploy. Record a sanitized route and dispatch trace from the configured runtime, including the exact served model and effort where observed and a reentry at the booked reset.

## Objective

Select and dispatch review seats through the spawner using the owner-ordered roster and reset-aware admission.

## Decision sources

- The supplied D-7358 and D-7360 brief fixes the order among eligible seats: agy `gemini-helium-high`, OpenCode `muse-ember-1.1` at max, then `claude-sonnet-5-5` at high. Only the spawner route supplies seats. Discover the exact `gemini-helium-high` identity from `agy models`, using the configured agy profile. `gemini-4-hydrogen` is deprecated, including the former high leg. A missing or unauthenticated model listing does not admit Helium (`docs/routing.md:256`, `rust/pg-spawnd/src/review_route.rs::eligible`).
- The base catalog records Hydrogen, the free Muse variant, and the Sonnet high model. These rows do not establish Helium availability, Muse max or an alias between Muse variants. Resolve the configured backend identity, effort, model family, window and tool admission using the registry and harness capability evidence. Keep catalog declarations for any separate consumers (`catalog/ai-registry.json:585`, `catalog/ai-registry.json:1722`, `catalog/ai-registry.json:1751`, `catalog/ai-registry.json:4134`).
- **Q1. Which OpenCode Muse provider serves the stated model and max variant?** Options are the existing OpenCode Go provider if discovery confirms both, or a separately approved OpenCode provider with equivalent verified capability. Default to discovery on the existing provider, keeping the leg unavailable until the exact model and effort are verified.
- **Q2. Which Sonnet high harness owns the third slot?** Options are the native Claude CLI or the agy Sonnet route if it can meet the same admission, quota and evidence requirements. Default to native Claude CLI because the base already supports that selector and a distinct quota domain is valuable. Keep one canonical Sonnet slot (`rust/pg-spawnd/src/review_route.rs::eligible`, `rust/pg-spawnd/src/cli_review.rs:349`).
- **Q3. Does the SUBQ suffix preserve a SubQ seat?** Options are the supplied three seats only or a separately authorized SubQ slot with its place and eligibility specified by the owner. Default to the supplied order. SubQ is outside automatic review admission even though the base paired it with Muse (`src/plangraph/planner/legs.py:262`).
- **Q4. Does Helium share the legacy Argon/Hydrogen quota pool?** Options are an exact Helium model booking or a shared pool supported by provider evidence and approved policy. Default to an exact Helium model booking, with harness, account and combo scope preserved. Keep existing Argon/Hydrogen behavior for legacy readers. The model names and `_event_keys` in the current reader establish no Helium alias (`src/plangraph/routing_support/leg_state.py::_event_keys`, `docs/spawner-leg-state.md:171`).

## State and ownership

Reuse the existing provider limit evidence and booking store. The baseline already releases a timed booking at equality in both the Python limit lookup and Rust health predicate. Keep that boundary. The route defect is that the new roster and its normalized Helium review key have no authoritative Rust admission path, while persisted provider status and historical health can currently influence independent selection paths. Read current active evidence for the selected harness, model, account and combo at route, dispatch and retry. A stored 429 row with a past or equal reset is diagnostic history, so its status code alone cannot keep a leg skipped or demoted in the owner order. An active independent booking, supported operator stop, missing capability or writer-family exclusion still applies. Review probes, provider-stop bookings and readers use the same normalized identity and existing SQLite evidence. The booked row format stays compatible. Use the existing limit reader semantics as an oracle for missing and historical data. Re-entry concerns fresh route results; live retry rechecks the active evidence on each candidate already in its route rather than rewriting completed attempts (`rust/pg-spawnd/src/launch.rs::request_for_launch`). Preserve reset-less fallback and new bookings. Leave the existing equality code and non-review quota readers unchanged (`src/plangraph/routing_support/leg_state.py:425`, `src/plangraph/routing_support/leg_state.py::_event_keys`, `rust/worker-core/src/health.rs::available`, `rust/pg-spawnd/src/review_health.rs::demote`, `rust/pg-spawnd/src/review_retry.rs::next`, `docs/spawner-leg-state.md:189`).


## Call paths

Make `placement::route` the authority for review route output, slot picks and fallbacks. Apply capability, capacity, risk and distinct-family gates before taking seats in roster order. Synchronize first leg, selected seats, coverage and fallbacks from that same result. Native and legacy-backed dispatch pass requests to that authority, including automatic replacement, and never derive seats from a client-side list. Existing pin/selector inputs cannot add an out-of-route seat. Historical health stays observable without reordering eligible seats away from the specified order. Preserve non-review routing and capacity/joins (`rust/pg-spawnd/src/placement.rs::route`, `rust/pg-spawnd/src/review_health.rs::demote`, `rust/worker-core/src/review_part_client.rs::supervisor_review_route`, `rust/plangraph-cli/src/review_dispatch.rs::spawn_one_seat`).

## Reuse

Reuse registry data, capability and distinct-family gates, the supervisor route and existing booking store. The Rust route owns candidate order, smart and pair selection and review alternates. Retire the hard-coded Python order, required slots and substitutes in `planner/legs.py`, the hard-coded smart roster and slot selection in `planner/seats.py`, and the native review-only ordering and selection branches in `planner/routing.py`. Where compatibility callers still use these entry points, allow a one-line call per replaced boundary into the Rust route/roster or seat selector. If a caller supplies candidates, Rust validates them against the same roster before picking. Legacy probe, evidence, artifact and catalog callers read a roster view of the same authority; historical recognition and declarations used by non-review roles may remain. The native Rust route must never call the Python review planner back (`src/plangraph/planner/legs.py:265`, `src/plangraph/planner/legs.py::routed_review_legs`, `src/plangraph/planner/seats.py::smart_review_legs`, `src/plangraph/planner/seats.py::pick_native_review_seats`, `src/plangraph/planner/routing.py::plan_spawn`, `rust/plangraph-cli/src/routing_policy.rs::run`).

Keep all selection behavior in Rust. For a merge blocked on these compatibility callers, stage independent mechanical cutovers and removal of the displaced roster lines. Under D-7207 and D-7358 each separately reviewed PR may delete Python and add at most one call into Rust at a replaced boundary, with at most ten lines added and deleted combined across all Python files in that PR. The tree budgets on those paths are per-PR ceilings, not cumulative allowances. Leave larger removals pending across bounded slices and require the duplicate-roster check before closing this item. Preserve shared non-review logic; keep existing tests while equivalent Rust tests establish the new review contract.


## Tests

- `review_roster_has_only_owner_order` drives route and slot dispatch with a controlled catalog. Assert exact names and effort and no deprecated or additional candidate. Exercise unavailable capability, strict two-family and writer-family exclusion in the same route.
- `booked_429_reenters_owner_order_at_reset` injects a listed and entitled Helium leg and a retained Helium 429 row, then drives the actual Rust route, launch and fallback at reset minus one, at reset and just after. Before reset Muse leads; at and after reset Helium is first again even though the expired 429 still appears in evidence and older attempts reported quota. A separate live exact-scope booking still holds, a different account stays independent, and legacy Argon/Hydrogen evidence does not hold Helium. The base fails to admit and reselect Helium through this route. Equality alone is a regression control, since the existing time readers already pass it.
- `native_and_cli_review_use_same_route` drives the two consumer paths and compares final selections. A stale client plan or explicit disallowed pin cannot select an extra leg. `review_compatibility_consumers_use_the_rust_roster` verifies planner, probe and seat enumeration return Rust policy selections and asserts the legacy hard-coded order and slot lists are gone. The base fails on duplicate sources and incompatible selection.

## Non-goals

Provider probing during spec work, additional review legs, changes to writer ordering, and treating route selection as witnessed completion.

## Acceptance

Run the card check. Deployment reports the effective selection, sources for observed identities and effort, and timed recovery for each supported quota domain.
