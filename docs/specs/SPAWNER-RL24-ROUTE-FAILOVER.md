# SPAWNER-RL24-ROUTE-FAILOVER

- plan_source. sb1 item contract from the attended batch order, D-3676, D-3685 and reliability design rev 3.10 sections 4.5 and 7.1–7.3. SHA-256 bb4be9eda1d44748820000ebf4c59815e6030d4f78b4aa3421662aff11dfe31a
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 65c1fdecb95794ff647c77bd2217908b0cf86b99c41ffb2b8d6599bbf87f3e7d
- tree SHA-256. 3e459c4e24c6076d57fedf0b45038dab184c750f7a9831e69226c74940d041cd
- evidence_after_deploy. Keep the empty registry disabled; record a shadow would_substitute and group-specific live canary after approved data arrives, with router GO per SHA before on.

## Objective

Validate and audit approved same-model route substitutes with an empty default registry.

## Decision sources

The source digest covers this UTF-8 contract locator, without a trailing newline.

> SPAWNER-RL24-ROUTE-FAILOVER — Validate and audit approved same-model route substitutes with an empty default registry. D-3676, D-3685 and reliability design rev 3.10 sections 4.5 and 7.1–7.3

The inspected design is `spawner-reliability-design.md`, rev 3.10 in the November 2 proposal directory of the decision repository. SHA-256 2f0745848f2581e59d3142349d034e8316de9f05d5003f58bc6fd7671aa3d486.

- D1. Validate `normalise` and `groups` in Rust against a trusted snapshot of full Leg rows. Use the rich `legs` and `review_seats` projection already emitted by `src/plangraph/planner/routing.py::SpawnPlan::to_dict` through `rust/pg-spawnd/src/placement.rs::route` for eligible candidates. Require registered id, route, canonical model, harness, tier, family, role and explicit training flag. `AdapterCatalog` is an id/role lookup only. A group lacking any full-row proof is invalid. Report rejected groups in shadow; in on, reject activation on an empty registry or any invalid group, including a mixed-validity registry.
- D2. Validate `D-<digits>`, every leg, canonical equality of entry and normalized catalog model, an explicit `trains_on_data=false`, and the ban on free OpenCode legs. `alt_only` cannot appear as primary or extra seat family. Mirror `src/plangraph/mimo_policy.py::check_mimo_path` and `is_mimo_id`; a registry authorization covers only the validated member. Match the existing Python test cases in `tests/test_mimo_provider_policy.py` using Rust fixtures.
- D3. `expand_routes` inserts eligible substitutions immediately after a failed original, before spares, preserving registry order and all policy filters. Resolve the actual served family from response-side provider/model identity against the approved metadata. `gateway_witness.rs:278–279` currently copies the request family, so the new substitution check must never use that field as proof. A mismatched family fails with `substitution_family_mismatch`; missing or ambiguous proof fails as unwitnessed and cannot provide a verdict.

## State and ownership

Read and validate a coherent registry snapshot once per routed decision. Off keeps the original order, shadow logs `would_substitute` with the decision evidence, and on records `attempts[].route_substitution{from,to,d_id}` and `ROUTE_SUBSTITUTED` from the same attempt. A failed or uncertain attempt retains its evidence; normal owner retry and cleanup handle leases and process state.

## Call paths

- E1. `rust/pg-spawnd/src/spawn.rs::spawn` validates candidates before primary/seat selection. Filter `alt_only` from original candidates before dispatch through `rust/pg-spawnd/src/seat_fallback.rs::start_seats`.
- E2. `rust/pg-spawnd/src/review_retry.rs` applies the substitution and validates the response-side family before booking a successful attempt or forwarding a review verdict. Modify `rust/pg-spawnd/src/gateway_witness.rs` and its tagged row decoder to expose authenticated served identity independently of the requested leg. Use the same admitted attempt path for eligible writer routes.

## Reuse

- R1. Reuse trusted rich route rows for candidate metadata, the existing tagged gateway response decoder and attempt events. Use RL18a's `leg_ref::switch_value` to read `PLANGRAPH_RELIABILITY_ROUTE_FAILOVER` before scalar or per-role `route_failover` in `reliability.json`. Values are off/shadow/on; absent or invalid is off.

## Documentation

Mapped documentation updates cover the affected behavior in `docs/REVIEW-METHOD.md`.

Create the listed one-rule fragments using the exact source path as the pattern. Map `rust/pg-spawnd/src/routes.rs` to `docs/spawner-reliability.md`.

Register and document the off, shadow and on route substitution behavior in `capabilities.toml` and `docs/spawner-reliability.md`.

## Tests

- X1. E1, changed. cargo target pg-spawnd::routes::rl24_validates_registry_and_mimo_policy. Asserts B1's registry checks.
- X2. E2, changed. cargo target pg-spawnd::routes::rl24_retry_order_and_served_family. Asserts B2's ordering and receipt checks.

- X3. E2, changed. cargo target pg-spawnd::gateway_witness::tests::rl24_substitution_uses_response_side_identity. Asserts B2's mismatch and absent/ambiguous witness cases, including when requested family looks correct.

## Non-goals

- N1. RL25 owns approved real groups and any data allow-list change. RL24 ships empty and leaves the Python Mimo policy unchanged.

## Open questions

- Where should the empty registry ship? Options are the daemon package root or an existing shared route data directory. Default is the daemon package root as listed in the card.

- Which approved complete catalog snapshot should back activation when an unavailable member is absent from a request's plan? Options are an authoritative full-row projection from the router or require complete proof in each admitted Rust decision and leave the group disabled otherwise. Default is refuse activation when any full row is unavailable. Keep the shipped registry empty.

## Acceptance

Run the card's `check_cmd`. Each focused Cargo filter must execute its named tests.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Missing D-id, unknown or incompletely described leg, wrong model, training or free OpenCode member is invalid. An empty or mixed-validity registry refuses on. Shadow logs which groups were rejected. | X1 |
| B2 | E2 | Alternatives precede spares and respect role, pause and ban filters. Alt-only stays out of primary and extra seats. A witnessed different family fails the substituted attempt; absent or ambiguous witness cannot produce a usable success. | X2 X3 |
| I3 | E2 | The HIGH slice passes fmt, clippy with warnings denied and tests; activation stays separate. | judged: release evidence / two non-writer families and the judge accept, and a GO names the SHA before any activation / CI, ACCEPTs, shadow and GO |
