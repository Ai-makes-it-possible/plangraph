# LEG-KIMI-K3.1-PRO-REVIEW-SEAT

plan_source: Supplied keeper digest and D-2038. The historical Kimi exclusion remains in force for other Kimi models. Candidate 045bf1588 supplies registration evidence and cites D-7215 for the exact leg.
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: 305b65d765ddac5d4078ff5e99ca1c1e50f527d611bc53de7a9f6c3506663e1c
tree SHA-256: ffef16dc46e49e0b5b08bd73d115fdd3bcbdb349e076b7e81e00e1f49c42d31a
evidence_after_deploy: Record authenticated model listing and one approved liveness receipt on each eligible OpenCode Go host before claiming served status.

## Objective

Register Kimi K3.1 Pro on OpenCode Go as a review and research candidate under the existing routing policy.

## Decision sources

D-2038 makes `catalog/ai-registry.json` authoritative. The checkout has the older `kimi-k3` model and OpenCode Go provider (`catalog/ai-registry.json:623,3852`), and a pending benchmark row for the Pro ID (`configuration/benchmark_data_pending.json:42`). Add the exact Pro model and native seat with family moonshot, OpenCode harness, Go subscription, review and research roles. Use the conservative 128k advertised window, 100000 usable request tokens and 16384 output cap from the candidate, pending measurement. Declare `tool_mode=prompt-only`, `web_access=false` and `tool_calls=unproven` until capability is witnessed. Ordinary prompt-only review and research can admit this candidate. `has_repository_review_tools` rejects it for repository-required reviews, and `Leg.has_web_tools` rejects it for web-required research or a stronger tool-mode request. See `src/plangraph/planner/route_policy.py:40–51` and `src/plangraph/planner/legs.py:117–119`. Listing establishes identity, and runtime discovery establishes serving. Reuse the candidate's explicit registry seat shape. Apply the exact D-7215 admission scope subject to verifying its protected decision when staffing. D-3084 remains in `src/plangraph/planner/route_policy.py::skip_reason`; a family-wide lift would exceed the request.

## State and ownership

The registry owns identity and declared capabilities. Provider discovery and quota own availability. The leg remains subject to context, privacy, same-family, tools, host, quota and benchmark gates. Use the existing Go subscription privacy property and preserve strict missing benchmark behavior. An absent or malformed registry cannot create a candidate.

## Call paths

Use `policy.spawner_seats` keyed by native leg ID, each value holding `model`, `harness`, `roles`, `tool_mode`, and `web_access`. Resolve the provider prefix with the registry's underscore key (`opencode_go`) and the model suffix with `models`. Rust `routing-policy catalog-seats` reads stdin `{"registry_path":string,"role":null|string}`. Python supplies the source-tree filename if it exists or the installed share/plangraph registry filename from the interpreter data directory. Null role returns all declared seats. A role returns the declared members for that role. stdout is `{"legs":[{...}],"eligible_leg_ids":[string,...]}`. Each object is `Leg` kwargs with exactly `id`, `tier`, `harness`, `model`, `family`, `windows`, `max_request_tokens`, `trains_on_data`, `roles`, `tool_mode`, `web_access`, and `benchmark_optional`. Set `id` from the seat key, `harness`, `model`, `roles`, `tool_mode` and `web_access` from the seat, `family` and usable token cap from the model, `tier` and `trains_on_data` from the provider's `tier` and `trains_on_prompts`. Derive windows in ascending order at advertised thresholds 128000, 256000 and 1000000. Set `benchmark_optional=true`. Python decodes `windows` and `roles` arrays as tuples and uses the existing defaults for other kwargs. Output ordering is stable by leg ID and has no ranking authority. Reject unknown references, bad roles and malformed data with nonzero status.

In `legs.py`, extend the existing final `DEFAULT_LEGS` assignment at line 346 with the loaded tuple in one native decode call line. Keep promotion of the existing Sol leg. The native candidate pool and `spawnable_legs` inherit the addition. In `routing.py::plan_spawn`, replace the existing `rank_evidence = {}` line at 638 with one line that preserves that local and, only for `native_review`, calls Rust once before the candidate loop with role `review`. Union `eligible_leg_ids` into a function-local `REVIEW_ORDER` membership view while preserving its original ordering for `REVIEW_ORDER[0]`. Keep the existing `elif` and its OpenAI, low-risk and large-context SubQ exceptions verbatim. No Rust subprocess runs inside the loop. Research admits through `research_route_pool` and the declared roles. Preserve all other gates. Keep the bench gap visible until source-backed data arrives.

## Reuse

Follow the routing-registry skill. Run its standard generated-surface checks and commit any regenerated changes only if this row feeds an existing declared surface. No new gateway combo or manually pinned route is required for the native seat. Match `rust/plangraph-cli/src/routing_policy.rs::run` and the Rust route fixtures.

## Tests

Add `registered_go_pro_is_eligible_for_review_and_research` through the normal route entry point with discovery and quota fixtures. Assert prompt-only admission in both roles, repository-tools and web-required refusals, family exclusion for a Moonshot writer, privacy and width gates, Go limit skip, wrong model/role refusal, and the older Kimi deny. Use a Rust fixture process to count exactly one role-membership query before a multi-candidate native review loop. Verify OpenAI, low-risk and large-context SubQ exceptions still pass. Add `catalog_seats_validate_exact_provider_and_role` through the Rust entry point and exercise checkout and installed resolution, invalid model refs and unproven tools.

## Non-goals

A new gateway combo, changes to fixed review precedence or benchmark measurements inferred from neighboring Kimi models.

## Acceptance

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test routing_policy && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test benchmark_rows && python tools/registry.py validate
```

The routing-policy dispatcher, catalog and route fixture overlap with the benchmark, provider-order and liveness specs. Assign file ownership before dispatch or sequence these changes on the reviewed integration head.
