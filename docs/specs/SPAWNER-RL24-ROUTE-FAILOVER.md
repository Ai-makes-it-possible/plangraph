# SPAWNER-RL24-ROUTE-FAILOVER

- plan_source. sb1 item contract from the attended batch order, D-3676, D-3685 and reliability design rev 3.10 sections 4.5 and 7.1–7.3. SHA-256 bb4be9eda1d44748820000ebf4c59815e6030d4f78b4aa3421662aff11dfe31a
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 9577f9be27937eba998e8874457990844cfae954a4da170164cfe460e8d2fc2d
- tree SHA-256. 1cbc02e15737582500f9ba86a39a27cbad37b07eeb1b2255d924b0791370aa6d
- evidence_after_deploy. Keep the empty registry disabled; record a shadow would_substitute and group-specific live canary after approved data arrives, with router GO per SHA before on.

## Objective

Validate and audit approved same-model route substitutes with an empty default registry.

## Decision sources

The source digest covers this UTF-8 contract locator, without a trailing newline.

> SPAWNER-RL24-ROUTE-FAILOVER — Validate and audit approved same-model route substitutes with an empty default registry. D-3676, D-3685 and reliability design rev 3.10 sections 4.5 and 7.1–7.3

The inspected design is `spawner-reliability-design.md`, rev 3.10 in the November 2 proposal directory of the decision repository. SHA-256 2f0745848f2581e59d3142349d034e8316de9f05d5003f58bc6fd7671aa3d486.

- D1. The registry schema is `normalise` plus `groups` with canonical `model`, `routes` and `d_id`. Each route has `leg`, `route_key`, `model` and `alt_only`. Read leg identity, tier and `trains_on_data` from the authoritative catalog via `rust/pg-spawnd/src/leg_ref.rs::AdapterCatalog`. Invalid groups are ignored with a reason. Active mode refuses an empty or invalid registry.
- D2. Validate `D-<digits>`, every leg, canonical equality of entry and normalized catalog model, an explicit `trains_on_data=false`, and the ban on free OpenCode legs. `alt_only` cannot appear as primary or extra seat family. Mirror `src/plangraph/mimo_policy.py::check_mimo_path` and `is_mimo_id`; a registry authorization covers only the validated member. Match the existing Python test cases in `tests/test_mimo_provider_policy.py` using Rust fixtures.
- D3. `expand_routes` inserts eligible registered alternatives immediately after their failed original, before seat spares; retain registry order and existing bans, pauses, role, family and no-fallthrough rules. Reject a substituted attempt whose authenticated served family differs with `substitution_family_mismatch` (`rust/pg-spawnd/src/review_retry.rs` served witness). Legacy explicit selections and unregistered model paths keep their existing validation.

## State and ownership

Read and validate a coherent registry snapshot once per routed decision. Off keeps the original order, shadow logs `would_substitute` with the decision evidence, and on records `attempts[].route_substitution{from,to,d_id}` and `ROUTE_SUBSTITUTED` from the same attempt. A failed or uncertain attempt retains its evidence; normal owner retry and cleanup handle leases and process state.

## Call paths

- E1. `rust/pg-spawnd/src/spawn.rs::spawn` validates candidates before primary/seat selection. Filter `alt_only` from original candidates before dispatch through `rust/pg-spawnd/src/seat_fallback.rs::start_seats`.
- E2. `rust/pg-spawnd/src/review_retry.rs` applies substitutions at retry and checks served family before publishing a verdict. Share `expand_routes` with any eligible writer fallthrough through the same per-attempt launch path.

## Reuse

- R1. Use the leg catalog adapter, retry order, existing attempt events and authenticated witness. Share config precedence with existing reliability switches in `rust/pg-spawnd/src/leg_ref.rs::configured_mode`. The route-shadow parser at `rust/plangraph-cli/src/route_shadow/groups.rs` is a reference for the distinct shadow collector.

## Tests

- X1. E1, changed. cargo target pg-spawnd::routes::rl24_validates_registry_and_mimo_policy. Asserts B1's registry checks.
- X2. E2, changed. cargo target pg-spawnd::routes::rl24_retry_order_and_served_family. Asserts B2's ordering and receipt checks.

## Non-goals

- N1. RL25 owns approved real groups and any data allow-list change. RL24 ships empty and leaves the Python Mimo policy unchanged.

## Open questions

- Where should the empty registry ship? Options are the daemon package root or an existing shared route data directory. Default is the daemon package root as listed in the card.

## Acceptance

Run the card's `check_cmd`. Each focused Cargo filter must execute its named tests.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Missing D-id, unknown leg, wrong model, training or free OpenCode leg are refused; aliases for one model and approved Mimo membership match the policy oracle; an empty or invalid registry refuses on. | X1 |
| B2 | E2 | Eligible alternatives precede spares; paused and banned legs are filtered; alt-only stays out of primary/extra seats; shadow keeps the original order; served-family mismatch fails the attempt. | X2 |
| I3 | E2 | The HIGH slice passes fmt, clippy with warnings denied and tests; activation stays separate. | judged: release evidence / two non-writer families and the judge accept, and a GO names the SHA before any activation / CI, ACCEPTs, shadow and GO |
