# AUTOOS-OUT-S4-HAIKU-LEG

- plan_source. Supplied item contract, 21 December at 12.33 UTC. SHA-256 of supplied title 3091cea47e98dd750ea3eaf3b913a204cbe4b3c615d6ad5cf3c7ca1a7e9c2514
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 76fcb518052a29893ac66a5613aaf426850bfa770cf5397b305c035836349294
- tree SHA-256. 76cd034e924af5cfdae19edc07149955725f9dbede1627d2e9a6f176f32911a6
- evidence_after_deploy. Capture argv and zero-launch evidence from fixture runs. Review the native and compatibility doors.

## Objective

Bind authorized Haiku review launches, including standalone fallback, to the same family and tool-scope policy.

## Decision sources

PR #868 is the reference. Its standalone helper forced prompt-only scope for the Haiku review model. Main's `src/plangraph/routing_support/clients.py::build_standalone_fallback_command` still uses the supplied `tool_mode`. Main's `docs/routing.md:54` separately excludes Claude from automatic implement routes. This amendment governs only authorized review selection and argv. It does not change the published route policy. D-7207 supersedes the archive's Python permissions. S3 owns cost admission and remains a dependency.

## State and ownership

The admitted catalog record owns family, canonical model, review role and registered scope. Before any provider launch, reject a writer-family match or an unauthorized override using the same admission results as other review seats. At render time use the admitted role and canonical identity for argv. Standalone and direct invocation must retain the same restricted review scope even if request data asks for broader tools. Keep settings isolated from the reviewed checkout and prompts on stdin. A refusal starts no child.

## Call paths

Add the Haiku review scope in the shared worker-core policy and use it from `rust/plangraph-cli/src/routing_policy.rs::run` alongside the existing Agy argv command. The Q2 compatibility prerequisite proposes `plangraph routing-policy claude-argv` as the native command for both direct and offline Claude argv rendering, following the existing `agy-argv` dispatch at `rust/plangraph-cli/src/routing_policy.rs:141`. The prerequisite lands the named command and both production delegates at parity before dispatch. S4 tightens the landed command’s Haiku policy. At `rust/pg-spawnd/src/launch.rs::LaunchAdapter::request_for_launch`, validate the prepared argv against that same scope before returning it to the supervisor. Refuse a widened or inconsistent prepared argv before provider start, even when supplied by the standalone adapter. Use the admitted catalog identity and already-prepared inline prompt. Preserve the settings-source fence, stdin payload, reviewed head and existing retry and refusal behavior.

- E1. Native CLI argv rendering.
- E2. Spawner review routing.
- E3. Spawner fallback launch.

## Reuse

Preserve existing admission. `rust/pg-spawnd/src/leg_ref.rs::admit_ref` resolves the leg reference and role. `src/plangraph/spawner/launch_spec.py::build` excludes the writer family, and `src/plangraph/planner/routing.py::hand_picked` requires an audited override reason. X2 protects the existing policies. The Python `src/plangraph/routing_support/claude_seat.py::claude_access_args` is the parity reference for unrelated Claude roles. Only the shared Rust scope owner enforces the new Haiku rule, and only for an admitted Haiku review launch. Keep the generic renderer’s explicit tool-mode contract exercised by `tests/test_claude_seat.py`. If the selected cutover would supersede any of those frozen tests, require the prerequisite owner to account for them with equivalent Rust coverage and an authorized retirement before rebasing S4.

## Tests

- X1. E1, changed. cargo target routing_policy_haiku::native_haiku_review_argv_preserves_scope. Asserts B1's observable result. File rust/plangraph-cli/tests/routing_policy_haiku.rs — new.
- X2. E2, preserved. cargo target review_route_policy::claude_effort_roles_and_explicit_only_options_follow_the_declared_policy. Asserts B2's observable result. File rust/pg-spawnd/tests/review_route_policy.rs — preserved.
- X3. E3, changed. cargo target haiku_review_launch::haiku_launch_scope_survives_offline_fallback. Asserts B3's observable result. File rust/pg-spawnd/tests/haiku_review_launch.rs — new.


## Non-goals

The package does not restore automatic Claude implementation or alter current family orders, review credit, or cost gate logic.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Call the installed native argv command for admitted Haiku review, a broader requested mode and non-review Claude controls. Assert the exact selected scope and prompt transport. | X1 |
| B2 | E2 | Keep the installed route policy regression and run the existing Haiku writer-family and hand-picked override regressions unchanged. Record these cases as baseline parity. | X2 |
| B3 | E3 | Drive the installed supervisor with an adapter fixture for each admitted render path. Assert both pass the same prompt-only argv and preserve inline stdin. Inject a widened argv on each path and require native refusal and zero provider starts. The base acceptance of an otherwise valid widened adapter output is the failing-first case. | X3 |

Map Haiku finding 15 to the widening regressions in X1 and X3 after reading the original finding. X2 and the existing routing-policy target are baseline parity. Before dispatch verify that the normal and offline Claude paths both call the native argv contract on the accepted base. The card probes for `claude-argv` in the committed Rust dispatch and compatibility caller before running its tests. X1 invokes that subcommand. If the approved prerequisite lands a different name or retires the compatibility caller, rebase both probes and X1 to the landed production entry before dispatch. Record both entry-point proofs. Attach witnessed reviews, green CI and GO evidence.

Run the card check. Test rows X1, X2, X3 appear in the card command and tree.

The docs-map row denotes the content-derived mapping file. Resolve its canonical path from the new source rule and freeze the exact path in the dispatch card when the source grouping is settled.

## Questions

- Q1. Which evidence supplies Haiku 15? Default: attach its original body. Option B: obtain owner approval for a substitute if inaccessible.
- Q2. Which migration makes the native argv contract authoritative? Default: keep this card blocked until a separately authorized parity-only prerequisite routes both existing Claude render paths through the native contract. Option B: approve a full retirement of the compatibility renderer first, then replace the card preflight with the equivalent production native ingress check. In either case, rebase the card to the landed owner paths before dispatch.
