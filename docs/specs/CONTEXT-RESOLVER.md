# CONTEXT-RESOLVER

- plan_source. Supplied keeper digest for `plangraph:CONTEXT-RESOLVER` in batch sb19-1102. SHA-256 of the reviewed input 97d20db234bf14d349793254cde258bae70261bc86aff59a8fc853284adc82b1
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. efaf82349432da152f09350683ad236287a3887ff6569cc1129418fbed32d7dc
- tree SHA-256. 667bce79a933ecf1b6cd9a68d429057ec5f10b695aaf4e2750d923e8f9fb61d4
- evidence_after_deploy. Record warm representative p95, one request per resolution, matching CLI and MCP payloads, and stale and adoption counts by role.

## Objective

Return one reproducible in-force item and rule context from a single coherent Keeper read.

## Decision sources

**Claim status: UNCLAIMABLE.** Coherent Keeper endpoint, native MCP registration and router status integration required. The card stays out of READY until the owner lands the prerequisites and the packet is amended.

D-5080, D-5112 and D-5115 assign the input contract to RULE-SCOPES, DECISIONS-INDEX and REPO-MIRROR. Read their typed identifiers and applicability fields. Resolve effective decisions at the snapshot revision. Include linked decisions regardless of age and recent operator decisions in a 48-hour window evaluated against the snapshot clock. The accepted 21 November handoff also requires evidence, exact base, pending decision and live children references.

## State and ownership

The Keeper response owns the item, graph revisions, rules and decision facts, and mirror watermark. Every blob and checkpoint reference binds to that watermark and snapshot generation. Missing or stale inputs return structured warnings or a named resolution error when required context cannot be delivered. Render ITEM, RULES, OPERATOR, WARNINGS and VERSIONS in a deterministic order. Include every applicable rule in full. Reject an undersized budget with required size. Stamp that coherent input and record changed or absent stamps in warn mode through later transitions. Failure to write an observation must be visible. Include direct dependency, rule-store and decision-store revisions and watched blob identities in the stamp. Treat a changed revision or watched blob as stale and rebuild from one read. When the mirror exceeds five minutes report degraded freshness and use the existing watchdog route. ITEM and RULES are required. OPERATOR becomes required when a linked decision exists.

## Call paths

Expose context and rules through `rust/pg-ctx/src/main.rs::run`. Publish a native `pg-ctx context-mcp` runtime with its own advertised `context` tool, authorized by the same client identity as `pg-ctx context`. Keep the local `rust/pg-mcp/src/lib.rs::tools_list` and `rust/pg-mcp/src/lib.rs::handle` fixture contract intact. Keep companion Python TOOLS and both fixture suites intact. Wire the actual MCP client registration and its deployment path in the activation amendment. Record and compare stamps in `rust/worker/src/keeper_claim.rs::claim_lane`, the native submit outbox at `rust/plangraph-cli/src/keeper_outbox/transport.rs::bind_submit`, during spawner preparation and at final launch. Include queued/retried launches and direct routes outside the two native clients when the route owners are verified. Invoke a bounded installed `pg-ctx` command over its versioned JSON boundary from other crates; keep git and syntax dependencies inside pg-ctx. Feed the same counted receipts to the owner of routerctl status, which `docs/stall-watchdog.md:67` identifies as external.

- E1. Exercise `context_resolver_uses_one_coherent_snapshot` at its entry point described below.
- E2. Exercise `context_resolver_refuses_budget_and_unbound_required_blobs` at its entry point described below.
- E3. Exercise `context_tool_matches_cli_resolution` at its entry point described below.
- E4. Exercise `context_stamp_warns_and_counts_stale_at_launch` at its entry point described below.
- E5. Exercise `claim_context_stamps_warn_and_preserve_claim` at its entry point described below.
- E6. Exercise `submit_context_stamps_persist_across_retry` at its entry point described below.

## Reuse

A legacy no-growth ceiling records a file already above the 400-line guidance at the pinned base. In that file make only in-place replacements or extractions, with no net growth. Keep added behavior in the scoped bounded files. A lower specific ceiling in the tree governs a file being split by this slice.

Before adding stamp wiring, move the existing launch output classification and non-Unix pipe capture to `launch/adapter_output.rs`. Move the existing resume and reopen command implementations to `native_writer_commands/resume.rs` and preserve their entry points. Keep each parent and new module at or below 400 lines. Match current launch refusals and resume behavior before extending stamp propagation. Keep the stamp policy in the context module.

Use `rust/pg-ctx/src/mirror.rs::Mirror`, its public watermark accessor, and its existing repository ownership. Share the Rust resolver between the CLI and the runtime tool. The package that owns the native context runtime owns transport and tool-list advertisement, leaving the legacy fixture snapshot isolated.

## Tests

Every named test below is new. The renderer’s `changed` marker applies to every test added by this implementation. The per-test annotation gives the file status.

- X1. E1, changed. cargo target context_resolver::context_resolver_uses_one_coherent_snapshot. Asserts B1's outcome. `rust/pg-ctx/tests/context_resolver.rs` (new test, new file).
- X2. E2, changed. cargo target context_resolver::context_resolver_refuses_budget_and_unbound_required_blobs. Asserts B2's outcome. `rust/pg-ctx/tests/context_resolver.rs` (new test, new file).
- X3. E3, changed. cargo target context_mcp::context_tool_matches_cli_resolution. Asserts B3's outcome. `rust/pg-ctx/tests/context_mcp.rs` (new test, new file).
- X4. E4, changed. cargo target pg-spawnd::context_stamp_tests::context_stamp_warns_and_counts_stale_at_launch. Asserts B4's outcome. `rust/pg-spawnd/src/context_stamp_tests.rs` (new test, new file).
- X5. E5, changed. cargo target pg_worker::keeper::state_tests::claim_context_stamps_warn_and_preserve_claim. Asserts B5's outcome. `rust/worker/src/keeper_state_tests.rs` (new test, changed file).
- X6. E6, changed. cargo target plangraph_cli::keeper_outbox::tests::submit_context_stamps_persist_across_retry. Asserts B6's outcome. `rust/plangraph-cli/src/keeper_outbox/tests.rs` (new test, changed file).

## Non-goals

Keep reference validation and spawn context packing in CARD-REFS and CARD-PREHYDRATED-CONTEXT respectively.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Count HTTP requests then assert output stability, snapshot revision, applicable rule set and linked and recent decisions. | X1 |
| B2 | E2 | Exercise strict budget, required watermark mismatch and adversarial paths, with no partial rules on refusal. | X2 |
| B3 | E3 | Start the deployed native stdio runtime. Discover context through tools/list and compare the authenticated call with the CLI over the same snapshot. Verify missing authorization refuses. Legacy parity remains intact. | X3 |
| B4 | E4 | Drive prepared and queued launch with changed and absent stamps and inspect run evidence without refusal. | X4 |
| B5 | E5 | Observe matching, stale and missing stamps during the real native claim path. Record a warning without blocking the valid claim. | X5 |
| B6 | E6 | Exercise deployed-submit-shaped outbox writes after a stale context, checking one recorded warn receipt and stable retry behavior. | X6 |

Run the card check from the checkout root.

```sh
# X1 context_resolver_uses_one_coherent_snapshot
# X2 context_resolver_refuses_budget_and_unbound_required_blobs
# X3 context_tool_matches_cli_resolution
# X4 context_stamp_warns_and_counts_stale_at_launch
# X5 claim_context_stamps_warn_and_preserve_claim
# X6 submit_context_stamps_persist_across_retry
if true; then printf '%s\n' 'UNCLAIMABLE - coherent Keeper endpoint, native MCP registration and router status integration required' >&2; exit 1; fi
```

The activation check must run each named executable case with its exact target and test filter and require a passing result for each X row before release.
After activation run the pg-ctx context_resolver and context_mcp test targets, the pg-worker claim check and the plangraph-cli library submit check (`-p plangraph-cli --lib`, declared by `rust/plangraph-cli/src/lib.rs:33`), and the pg-spawnd context_stamp tests. Record all four deployed transition receipts, matching CLI/MCP results, and observed router role totals and p95.

The heldout check carries the same hold. At activation replace it with an independent regression for this card’s declared risks and require a named passing result.

## Open questions

- Q1. Where are the deployed Keeper aggregate read, native MCP registration and router status reader? Options are extend the prerequisite's authorized native endpoints or schedule the required owner ports. Default is bind the actual server, registration, claim/submit routing and status file paths before release.
- Q2. Which public budget unit applies? Options are UTF-8 bytes or the agreed versioned token estimator. Default is UTF-8 bytes pending agreement with CARD-PACK-TOKENS.
