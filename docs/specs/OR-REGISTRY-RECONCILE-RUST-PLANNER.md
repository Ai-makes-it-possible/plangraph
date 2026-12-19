# OR-REGISTRY-RECONCILE-RUST-PLANNER

- plan_source. Keeper item `plangraph:OR-REGISTRY-RECONCILE-RUST-PLANNER` and checkpoint 1 of slice 2 in `docs/specs/OR-REGISTRY-RECONCILE.md`.
- base commit. c4fac016f53388403c4d5daf184d54ef59524558
- card SHA-256. bc25fad73d73b9316523ba023b842ac5e62424ee6da7c0213e8ab0ef7f4a44be
- tree SHA-256. f9c809df47986d9ab39ce4bfaf81fc01c76bdf9b7d5b73e043578acf1011e3b3
- evidence_after_deploy. Preserve the default, installed and restored planner inputs and ordered Rust parity output for design review. Fleet read-back is part of the dispatch checkpoint.

## Objective

Implement the Rust candidate projection used before route ranking. Slice 1 of OR-REGISTRY-RECONCILE landed in PR #1441 (D-7262 in `plangraph-data:router/docs/decisions-log.md:7030`). This checkpoint supplies the typed input to the downstream Rust dispatch and exercises it with replay data while the fleet uses slice 1.

## Decision sources

- D-c in `docs/specs/OR-REGISTRY-RECONCILE.md` owns the permanent exclusion. Use exact normalized harness/executable identity for native Muse CLI and direct provider/model identity for Meta. Include both `meta/` and `console-meta/` and their registered direct aliases. Use `catalog/ai-registry.json` provider identifiers with the two default rows in `src/plangraph/planner/legs.py::DEFAULT_LEGS` as the test oracle. OpenCode Go/Zen Muse and OpenRouter vendor models keep their existing eligibility. Do not infer provider identity from a substring of a model label.
- Use the Leg fields `id`, `harness`, `model`, `roles`, `disabled` and `expires` from `src/plangraph/planner/legs.py::Leg`. Current installed facts supersede stale rows with the same identity. Keep stale-only rows for explanations and evaluate them under the same D-c predicate. A current row and a restored row claiming the same ID with differing launch identities cannot authorize that restored binding.
- A permanent block has no expiry. An ordinary disabled reason with a finite expiry blocks only while `now < expires` as in `legs.py::leg_active`. Pass one clock reading across the whole projection. Keep disabled reasons role-scoped and ordered as in `src/plangraph/planner/routing.py:627`. Permanent reasons use code `gateway_transport_disabled`, a nonempty diagnostic naming the transport, and the existing `leg_disabled` evidence shape.

## State and ownership

Projection is a pure Rust function over resolved facts, role and clock. It returns eligible rows in input order for the existing ranking rules plus structured skips. It owns no cache, permits, credentials or process state. Explicit-reference errors retain candidate identity and the refusal reason without producing a request.

## Call paths

- In this checkpoint drive the Rust route-plan input path from the parity fixture. Feed default, installed and restored leg rows through the same typed constructor and eligibility projection before making any ranking or seat decision. The caller supplies the full rows (including resolved execution identity), since `rust/pg-spawnd/src/leg_ref.rs::AdapterCatalog::legs` currently projects only reference fields.
- Retain request validation, benchmark ordering and review seat selection as acceptance oracles at `src/plangraph/planner/routing.py::route_card` and `::plan_spawn`. Stable filtering preserves the relative order of eligible candidates. Consume the projected list before downstream production ranking in OR-REGISTRY-RECONCILE-RUST-DISPATCH. Production door edits and Python deletions belong to that checkpoint.

## Reuse

Use the current policy fields and skip row shape. Keep ranking and seat responsibilities at their current boundary. Extend the shared worker-core routing module at the second checkpoint rather than growing another provider classifier in the spawner or CLI.

## Tests

- `default_installed_and_stale_transport_reasons` drives `project_candidates` with all three input sources and asserts exact reasons for both prohibited transports. Include current aliases, a restored enabled row with expiry, conflicting IDs, a credential-present row, and eligible OpenCode and OpenRouter controls. The base has no Rust exclusion projector that accepts those inputs.
- `eligible_role_order_and_expiry_match_planner` drives the same entry point with frozen role-specific inputs from `plan_spawn`. Compare eligible IDs in order and reason data at before, at and after expiry, with writer-family and repository-tool controls taken from the existing route fixture. A wrong filter, reordering or a permanent exclusion that expires fails the fixture.

## Non-goals

Fleet configuration, catalog rendering, reranking, review quorum edits, supervisor recovery and launch wiring belong to other slices. Python remains frozen under D-7207.

## Acceptance

Run the card's Rust test target. Record the parity input and result, including the clock used, and size the changed files against the parent checkpoint limit before review. Tree budgets are added plus deleted line estimates for this checkpoint.
