# AUTOOS-OUT-S4-HAIKU-LEG

- plan_source. Supplied item contract, 21 December at 12.33 UTC. SHA-256 of supplied title 3091cea47e98dd750ea3eaf3b913a204cbe4b3c615d6ad5cf3c7ca1a7e9c2514
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 6e2041c6f715856514905653f1b8a500c55f3fe61f96ed42a9327a4b5b2f463e
- tree SHA-256. 3aa3f9e8c412e43bdf15f177dd931ca624a95627c0baa1f0cc8e4d81c15d8a95
- evidence_after_deploy. Capture argv and zero-launch evidence from fixture runs. Review the native and compatibility doors.

## Objective

Bind authorized Haiku review launches, including standalone fallback, to the same family and tool-scope policy.

## Decision sources

PR #868 is the reference. Its standalone helper forced prompt-only scope for the Haiku review model. Main's `src/plangraph/routing_support/clients.py::build_standalone_fallback_command` still uses the supplied `tool_mode`. Main's `docs/routing.md:54` separately excludes Claude from automatic implement routes. This amendment governs only authorized review selection and argv. It does not change the published route policy. D-7207 supersedes the archive's Python permissions. S3 owns cost admission and remains a dependency.

## State and ownership

The admitted catalog record owns family, canonical model, review role and registered scope. Before any provider launch, reject a writer-family match or an unauthorized override using the same admission results as other review seats. At render time use the admitted role and canonical identity for argv. Standalone and direct invocation must retain the same restricted review scope even if request data asks for broader tools. Keep settings isolated from the reviewed checkout and prompts on stdin. A refusal starts no child.

## Call paths

Add native Claude argv to `rust/plangraph-cli/src/routing_policy.rs::run`, beside the native Agy argv integration. Require Q2's migration to route the normal `build_command` Claude path and its offline fallback through that same owner before acceptance. Treat plain and catalog-qualified Haiku as equivalent only after resolving an admitted identity. Revalidate the prepared route when retry changes the leg. Preserve non-review role semantics and existing no-route results.

- E1. Native CLI argv rendering.
- E2. Spawner review routing.
- E3. Spawner fallback launch.

## Reuse

Use `rust/pg-spawnd/src/leg_ref.rs::admit_ref` through the existing spawner call paths. The Python `src/plangraph/routing_support/claude_seat.py::claude_access_args` is the read-only parity reference for unrelated Claude roles. Use Rust `rust/plangraph-cli/src/routing_policy.rs::run` for native ingress. The native argv port and compatibility cutover must land as a single capability migration or in separately ordered parts with one production owner.

## Tests

- X1. E1, changed. cargo target routing_policy_haiku::native_haiku_review_argv_preserves_scope. Asserts B1's observable result. File rust/plangraph-cli/tests/routing_policy_haiku.rs — new.
- X2. E2, changed. cargo target review_route_policy::explicit_haiku_review_checks_writer_family. Asserts B2's observable result. File rust/pg-spawnd/tests/review_route_policy.rs — changed.
- X3. E3, changed. cargo target haiku_review_launch::haiku_launch_scope_survives_offline_fallback. Asserts B3's observable result. File rust/pg-spawnd/tests/haiku_review_launch.rs — new.


## Non-goals

The package does not restore automatic Claude implementation or alter current family orders, review credit, or cost gate logic.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Call the installed native argv command for admitted Haiku review, a broader requested mode and non-review Claude controls. Assert the exact selected scope and prompt transport. | X1 |
| B2 | E2 | Drive explicit Haiku review routing with a different reviewer family, a Claude writer and missing override evidence. Probe installed policy rather than calling an isolated parser. | X2 |
| B3 | E3 | Use a fake provider at the actual launch adapter. Compare direct and offline argv with the same reviewed input, assert no launch on blocked route and cover inline prompt delivery. | X3 |

Map Haiku finding 15 and each preserved parity case to failing-first assertions before dispatch. Run the documented native and adapter checks after Q2 and attach the witnessed review, green CI and GO evidence.

Run the card check. Test rows X1, X2, X3 appear in the card command and tree.

The docs-map row denotes the content-derived mapping file. Resolve its canonical path from the new source rule and freeze the exact path in the dispatch card when the source grouping is settled.

## Questions

- Q1. Which evidence supplies Haiku 15? Default: attach its original body. Option B: obtain owner approval for a substitute if inaccessible.
- Q2. Where does the frozen Python caller move? Default: record a separate prerequisite for the authorized Rust delegate at both Claude render doors and validate the final joined behavior. Option B: retire the legacy launch adapter after its callers are on native spawner ingress. Neither migration is presumed approved by this card.
