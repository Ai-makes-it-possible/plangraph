# CONTEXT-RESOLVER

plan_source. Supplied keeper digest for `plangraph:CONTEXT-RESOLVER` in batch sb19-1102.
base commit. `00bd13543`.
card SHA-256. `08bb193555e511da6fc265a4c7307695570b0baed6b60b21848f13cfa61a3275`.
tree SHA-256. `c2eafb5816f44b0f69e4046e0761dc55a979653b5c581a3fae8cb1fc322f78c3`.
evidence_after_deploy. Record warm representative p95, one request per resolution, matching CLI and MCP payloads, and stale and adoption counts by role.

## Objective

Return one reproducible in-force item and rule context from a single coherent Keeper read.

## Decision sources

D-5080, D-5112 and D-5115 assign the input contract to RULE-SCOPES, DECISIONS-INDEX and REPO-MIRROR. Read their typed identifiers and applicability fields. Resolve effective decisions at the snapshot revision. Include linked decisions regardless of age and recent operator decisions in a 48-hour window evaluated against the snapshot clock. The accepted 21 November handoff also requires evidence, exact base, pending decision and live children references.

## State and ownership

The Keeper response owns the item, graph revisions, rules and decision facts, and mirror watermark. Every blob and checkpoint reference binds to that watermark and snapshot generation. Missing or stale inputs return structured warnings or a named resolution error when required context cannot be delivered. Render ITEM, RULES, OPERATOR, WARNINGS and VERSIONS in a deterministic order. Include every applicable rule in full. Reject an undersized budget with required size. Stamp that coherent input and record changed or absent stamps in warn mode through later transitions. Failure to write an observation must be visible. Include direct dependency, rule-store and decision-store revisions and watched blob identities in the stamp. Treat a changed revision or watched blob as stale and rebuild from one read. When the mirror exceeds five minutes report degraded freshness and use the existing watchdog route. ITEM and RULES are required. OPERATOR becomes required when a linked decision exists.

## Call paths

Add context and rules beside nav in `rust/pg-ctx/src/main.rs::run`. Extend the native Keeper MCP runtime around `rust/pg-mcp/src/lib.rs::tools_list`. Preserve the existing local-only fixture behavior of `rust/pg-mcp/src/lib.rs::handle`; it currently refuses all tool calls and has no authenticated transport. Route the active server through an injected resolver client, bound to the authenticated request. One authenticated Keeper request retrieves the aggregate payload. Record and compare stamps through the claim and submit client, spawner preparation and final launch, including queued launch. Surface adoption and stale counts in router status using the same receipts. Server-side stamp refusal belongs to CONTEXT-STAMP-ENFORCE.

## Reuse

Use `rust/pg-ctx/src/mirror.rs::Mirror` and its public watermark accessor. Extend the mirror module with a bounded blob read at the declared commit if the upstream aggregate needs it. Existing nav queries via `rust/pg-ctx/src/nav/mod.rs::navigate` are separate and continue to operate.

## Tests

| ID | Test | File | Status | Entry point and expected result |
| --- | --- | --- | --- | --- |
| E1 | `context_resolver_uses_one_coherent_snapshot` | `rust/pg-ctx/tests/context_resolver.rs` | new | Count HTTP requests then assert output stability, snapshot revision, applicable rule set and linked and recent decisions. |
| B1 | `context_resolver_refuses_budget_and_unbound_required_blobs` | `rust/pg-ctx/tests/context_resolver.rs` | new | Exercise strict budget, required watermark mismatch and adversarial paths, with no partial rules on refusal. |
| X1 | `context_tool_matches_cli_resolution` | `rust/pg-mcp/tests/context_tool.rs` | new | Compare the MCP tool response to the CLI for the same pinned fixture. |
| X2 | `context_stamp_warns_and_counts_stale_at_launch` | `rust/pg-spawnd/src/context_stamp_tests.rs` | new | Drive prepared and queued launch with changed and absent stamps and inspect run evidence without refusal. |

## Non-goals

Keep reference validation and spawn context packing in CARD-REFS and CARD-PREHYDRATED-CONTEXT respectively.

## Acceptance

Run from the checkout root.

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p pg-ctx --test context_resolver && \
cargo test --locked --manifest-path rust/Cargo.toml -p pg-mcp --test context_tool && \
cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd context_stamp
```

Before claim, amend the card for the dependency-owned server and status files. Before closure, time warm deployed reads, demonstrate p95 under one second, and observe stamped claim, submit, spawn and launch receipts.

## Open questions

- Q1. Which native Keeper aggregate-read and router status entry points will be delivered by the dependencies? Options are extend their authenticated native dispatch or schedule the necessary Rust port first. Default is bind to the dependency-owned dispatch and hold claim until concrete caller and deployment paths are recorded.
- Q2. Which budget unit should context and rules expose? Options are UTF-8 bytes or a versioned token estimator used across the pack. Default is UTF-8 bytes with the unit included in diagnostics, pending agreement with CARD-PACK-TOKENS.
