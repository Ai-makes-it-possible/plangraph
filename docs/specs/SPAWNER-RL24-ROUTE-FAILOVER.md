# SPAWNER-RL24-ROUTE-FAILOVER

- plan_source. sb1 item contract from the attended batch order, D-3676, D-3685 and reliability design rev 3.10 sections 4.5 and 7.1–7.3. SHA-256 bb4be9eda1d44748820000ebf4c59815e6030d4f78b4aa3421662aff11dfe31a
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 5d2bf7435e11996dcca3b52b7b48335d13897bb284973820ad89530f7fc31980
- tree SHA-256. 720d70ac686f235e6ecf11b2722f17c655036fb435cd0e5157fa2dd370bb095b
- evidence_after_deploy. Keep the empty registry disabled; record a shadow would_substitute and group-specific live canary after approved data arrives, with router GO per SHA before on.

## Objective

Validate and audit approved same-model route substitutes with an empty default registry.

## Decision sources

The source digest covers this UTF-8 contract locator, without a trailing newline.

> SPAWNER-RL24-ROUTE-FAILOVER — Validate and audit approved same-model route substitutes with an empty default registry. D-3676, D-3685 and reliability design rev 3.10 sections 4.5 and 7.1–7.3

The inspected design is `spawner-reliability-design.md`, rev 3.10 in the November 2 proposal directory of the decision repository.

- D1. Validate the whole registry against one trusted, complete router-published Leg snapshot supplied to Rust before any request is filtered. It uses the input fields defined by `src/plangraph/planner/legs.py::Leg` and approved route identity. Require full id, route, canonical model, harness, tier, family, roles and explicit training flag for every registered member. Absence from the complete snapshot is invalid. At activation, an empty or mixed-validity registry, or a missing/incompatible catalog snapshot, refuses enabling the switch. Shadow reports rejected groups.
- D2. Validate `D-<digits>`, every leg, canonical equality of entry and normalized catalog model, an explicit `trains_on_data=false`, and the ban on free OpenCode legs. `alt_only` cannot appear as primary or extra seat family. Mirror `src/plangraph/mimo_policy.py::check_mimo_path` and `is_mimo_id`; a registry authorization covers only the validated member. Match the existing Python test cases in `tests/test_mimo_provider_policy.py` using Rust fixtures.
- D3. `expand_routes` inserts eligible substitutions immediately after a failed original, before spares, preserving registry order and all policy filters. Resolve the actual served family from response-side provider/model identity against the approved metadata. `gateway_witness.rs:278–279` currently copies the request family, so the new substitution check must never use that field as proof. A mismatched family fails with `substitution_family_mismatch`; missing or ambiguous proof fails as unwitnessed and cannot provide a verdict.

## State and ownership

Pin the validated catalog and registry revisions together at activation. Recheck replacements before publishing them. An invalid refresh leaves substitution disabled and retains ordinary routing. For each request intersect the valid groups with that plan's eligible legs and seats; an empty intersection preserves the original plan. Off keeps the original order, shadow logs `would_substitute` with the decision evidence, and on records `attempts[].route_substitution{from,to,d_id}` and `ROUTE_SUBSTITUTED` from the same attempt. A failed or uncertain attempt retains its evidence; normal owner retry and cleanup handle leases and process state.

## Call paths

- E1. After configuration validation, `rust/pg-spawnd/src/spawn.rs::spawn` applies the valid group set to the trusted per-request plan from `rust/pg-spawnd/src/placement.rs::route`. Missing candidates are ineligible for that request. Filter alt-only members before primary and extra-seat selection through `rust/pg-spawnd/src/seat_fallback.rs::start_seats`.
- E2. `rust/pg-spawnd/src/review_retry.rs` applies the substitution and validates the response-side family before booking a successful attempt or forwarding a review verdict. Modify `rust/pg-spawnd/src/gateway_witness.rs` and its tagged row decoder to expose authenticated served identity independently of the requested leg. Use the same admitted attempt path for eligible writer routes.

## Reuse

- R1. Use `src/plangraph/planner/routing.py::SpawnPlan::to_dict` for current eligibility, and the tagged response decoder and attempt events for witness and accounting. The RL18a raw switch reader is a prerequisite. Read `PLANGRAPH_RELIABILITY_ROUTE_FAILOVER` before scalar or per-role `route_failover` in `reliability.json`. Values are off/shadow/on; absent or invalid is off.

## Documentation

Mapped documentation updates cover the affected behavior in `docs/REVIEW-METHOD.md`.

Create the listed one-rule fragments using the exact source path as the pattern. Map `rust/pg-spawnd/src/routes.rs` to `docs/spawner-reliability.md`.

Register and document the off, shadow and on route substitution behavior in `capabilities.toml` and `docs/spawner-reliability.md`.

Before dispatch, replace each docs-map placeholder in the card and tree with the canonical fragment path derived from the mapped source pattern by SHA-256. Recompute both spec digests after expansion. The placeholder identifies one fragment.

## Tests

- X1. E1, changed. cargo target pg-spawnd::routes::rl24_validates_registry_and_mimo_policy. Asserts B1's registry checks. Test files: `rust/pg-spawnd/src/routes.rs` (new).
- X2. E2, changed. cargo target pg-spawnd::routes::rl24_retry_order_and_served_family. Asserts B2's ordering and receipt checks. Test files: `rust/pg-spawnd/src/routes.rs` (new).

- X3. E2, changed. cargo target pg-spawnd::gateway_witness::tests::rl24_substitution_uses_response_side_identity. Asserts B2's mismatch and absent/ambiguous witness cases, including when requested family looks correct. Test files: `rust/pg-spawnd/src/gateway_witness_tests.rs` (changed).

## Non-goals

- N1. RL25 owns approved real groups and any data allow-list change. RL24 ships empty and leaves the Python Mimo policy unchanged.

## Open questions

- Where should the empty registry ship? Options are the daemon package root or an existing shared route data directory. Default is the daemon package root as listed in the card.

- Which approved router export will publish the complete catalog, and how is its revision associated with the group registry? Default is hold activation until the owner supplies a revision-bound full snapshot. Offline fixtures provide complete and incomplete examples; live request projections never serve as the activation catalog.

## Acceptance

Run the card's `check_cmd`. Each focused Cargo filter must execute its named tests.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | An unknown or incomplete member in the full activation snapshot, a missing D-id, wrong model, training or a free OpenCode member is invalid. Empty and mixed-validity registries refuse activation. A valid group missing one member from a request plan still serves the request without that member. | X1 |
| B2 | E2 | Eligible alternatives precede spares. Members filtered out for role, context window, pause or ban are skipped without invalidating the group. Alt-only members stay out of primary and extra seats. A witnessed mismatch fails the substituted attempt. Absent or ambiguous witness cannot produce a usable success. | X2 X3 |
| I3 | E2 | The HIGH slice passes fmt, clippy with warnings denied and tests; activation stays separate. | judged: release evidence / two non-writer families and the judge accept, and a GO names the SHA before any activation / CI, ACCEPTs, shadow and GO |
