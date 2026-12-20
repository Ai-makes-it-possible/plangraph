# MODEL-PROVIDER-ORDER

plan_source: Supplied keeper digest and D-6083. The prerequisite LE-NATIVE-SONNET-LEG-BOOKED-ON-AGY-QUOTA is done.
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: 7dd4cea16a66cc00492ee38ff8beb07ac1945b47bbf878193b8b6051c4369a60
tree SHA-256: bd2523f158bf35889ed20c585a2df8af797a9d6d777f7c4eef0ab7d7729bfeeb
evidence_after_deploy: Capture a served Sonnet preview and one approved run with the first provider limited, showing provider-attributed skips, the alternate provider and the correct quota ledger key.

## Objective

Resolve model-level requests through operator-ordered provider legs with separate quota state and attributable route and run evidence.

## Decision sources

D-6083 orders Sonnet providers AGY then Claude subscription. Use a single operator-edited provider-order map keyed by canonical model, with declared variant and provider leg references in the registry. First row maps canonical Sonnet 5.5 to AGY then Claude subscription. Canonical model matching preserves requested effort and role. A repeated provider, unknown model reference, missing order for an explicitly grouped model, or incompatible effort mapping refuses configuration. Exact leg selectors keep their pin semantics. An exact provider-qualified model selector still constrains that request to the named provider, and an unqualified model selector tries the whole configured provider list. Model seats in a routed list use the same expansion with the card's role and restrictions. Declare provider identities independently of harness and model-family names. An operator can reorder or extend groups using config alone. Add representative Gemini and DeepSeek fixture groups to prove the mechanism generalizes.

At base, `rust/pg-spawnd/src/leg_ref.rs::resolve_leg` resolves a single catalog reference, `::admit_ref` converts it into a leg selector, and `src/plangraph/spawner/service.py:647–672` builds a pin with the ordinary route as fallthrough. The completed Sonnet prerequisite already scopes AGY event keys by harness (`src/plangraph/routing_support/leg_state.py::{leg_key,LegStateStore.leg_status}`). Reuse that separation and preserve intentional sharing among variants of a provider pool. Provider fallback cannot bypass privacy, family independence, effort, spend and pin restrictions.

## State and ownership

The registry owns model equivalence and order. The spawner owns selection and attempt evidence. Provider/account/combo state and host serving observations remain with existing owners. Resolve the provider list once at admission and record its ordered candidates with configuration identity in the existing run record. For each eligible attempt record canonical model, provider, exact leg, reason and quota identity. Provider unserved, limit, inaccessible harness and policy exclusion remain distinguishable. A provider failure updates its own quota key. Stored records predating the provider field stay readable. Re-entry uses the admitted tuple for an existing run, with fresh quota checks. Dry-run reports the same order and skips without marking quota or reserving a provider. A refused or failed attempt follows the existing reservation cleanup.

## Call paths

Use one Rust resolver from both a model seat list and explicit model selection. Native admission distinguishes a model request from an exact pin and forwards the ordered candidate facts to the existing planner boundary. The normal CLI and MCP `plangraph_agent_route` and spawn calls surface provider on each ordered leg and any skip. Keep previously accepted unambiguous model aliases and pin refusal behavior. The Python changes each delete the superseded selection or serialization logic and use one Rust call line per edited path with the current carrier types. Let normal planning and launch consume provider-ordered candidates. After a named unavailable or quota refusal, try the next eligible provider for that model first. Ordinary model output failures remain terminal under the existing policy. Existing general-route fallthrough applies only after the model group is exhausted and when the original request permits it. Attach each provider decision to the existing attempts and chosen-leg record. Retries and resume retain identity and the normal audit path.

## Reuse

Use the registry model/provider data, `leg_ref::admit_ref`, the current `SpawnService` pin and fallthrough paths, and current provider-aware leg-state helpers. Extend the existent DTOs and use their older optional-field readers. No second ledger or provider-specific selector.

## Tests

- `provider_order_uses_exact_model_effort_and_config_order` exercises the native resolver with Sonnet plus two other grouped models, reordered providers, invalid/duplicate rows and a non-grouped exact leg.
- `model_selector_preserves_provider_candidates_across_mcp_admission` exercises the real route adapter with a limited AGY provider and served Claude subscription. Verify each skip and choice has provider/model/leg, AGY quota remains isolated, and a reversed config reverses healthy provider priority.
- `model_spawn_persists_provider_fallback_without_cross_booking` runs through the spawn path with fixture providers, including a limited or unserved first provider, an exact provider pin, impossible privacy or writer-family request, dry-run, and two providers exhausted. Assert the recorded order and liveness/quota reasons and exactly one reservation per actual attempt.

## Non-goals

New provider offerings or quotas, global ordering across different models, and replacing the existing leg-state store.

## Acceptance

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test routing_policy && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd leg_ref && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test review_route_policy
```

Apply the provider-order adapter after reconciling overlapping changes to the registry, routing dispatcher and planner bridge from Kimi and liveness. Use one writer for the shared route fixture or dispatch after the Muse fixture lands.
