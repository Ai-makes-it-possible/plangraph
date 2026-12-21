# MODEL-PROVIDER-ORDER

plan_source: Supplied keeper digest and D-6083. The prerequisite LE-NATIVE-SONNET-LEG-BOOKED-ON-AGY-QUOTA is done.
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: 299775bb0bcee51dad720a87b8ac480e3bf2064b4240f782bcb436b0a59c1bf5
tree SHA-256: c60def0ba99d2779d5d6dc4813af72bcb47fcdaa1778b3407a4707ed1d9b8f2a
evidence_after_deploy: Capture a served Sonnet preview and one approved run with the first provider limited, showing provider-attributed skips, the alternate provider and the correct quota ledger key.

## Objective

Resolve model-level requests through operator-ordered provider legs with separate quota state and attributable route and run evidence.

## Decision sources

D-6083 orders Sonnet providers AGY then Claude subscription. Add `policy.model_provider_order`, an object keyed by canonical model ID. Each value has `order` (array of unique provider IDs), `default_effort` (a key from `efforts`), and `efforts` (object keyed by requested effort). Each effort value maps provider IDs from `order` to exact native leg IDs. An omitted provider at a specific effort has no equivalent. The initial rows are:

| Model | Provider order | Default effort | Exact effort bindings |
| --- | --- | --- | --- |
| `claude-sonnet-5.5` | `agy`, `claude-subscription` | `high` | `medium` has `agy → agy-sonnet-5.5`. `high` has `agy → agy-claude-sonnet-5-5-high` and `claude-subscription → claude-sonnet-5-5-high`. `xhigh` has `claude-subscription → claude-sonnet-5-5-xhigh`. |
| `gemini-4-argon` | `agy`, `opencode-go` | `medium` | `low` has `agy → agy-gemini-4-argon-low`. `medium` has `agy → agy-gemini-4-argon-medium`. No Go native leg exists at this base. |
| `deepseek-v4.1-flash` | `opencode-go`, `omniroute` | `default` | `default` has `opencode-go → opencode-go-deepseek-v4-flash` and `omniroute → omniroute-deepseek-flash`. |

The Sonnet and DeepSeek legs are defined in `src/plangraph/planner/legs.py:134,200,226,255–258,277–296`. The Gemini Go model is a benchmark row (`src/plangraph/routing_support/catalog_seed.py:380`), which grants no native leg. Render its missing binding as `effort_not_served` and cover a second equivalent Go entry in an isolated fixture. AGY Argon stays subject to existing role restrictions. Bare Sonnet effort aliases normalize to the corresponding explicit effort entry. Provider-qualified selectors restrict to their provider, and an exact leg bypasses expansion. A repeated provider, unknown leg reference, invalid default, cross-provider binding or incompatible effort fails registry validation. Consume a route seat request as `{model:string,provider:null|string,effort:null|string}`. Selection retains role, effort and policy gates. An unqualified request uses the map's order for the entire group.

At base, `rust/pg-spawnd/src/leg_ref.rs::resolve_leg` resolves a single catalog reference, `::admit_ref` converts it into a leg selector, and `src/plangraph/spawner/service.py:647–672` builds a pin with the ordinary route as fallthrough. The completed Sonnet prerequisite already scopes AGY event keys by harness (`src/plangraph/routing_support/leg_state.py::{leg_key,LegStateStore.leg_status}`). Reuse that separation and preserve intentional sharing among variants of a provider pool. Provider fallback cannot bypass privacy, family independence, effort, spend and pin restrictions.

## State and ownership

The registry owns model equivalence and order. The spawner owns selection and attempt evidence. Provider/account/combo state and host serving observations remain with existing owners. Resolve the provider list once at admission and record its ordered candidates with configuration identity in the existing run record. For each eligible attempt record canonical model, provider, exact leg, reason and quota identity. Provider unserved, limit, inaccessible harness and policy exclusion remain distinguishable. A provider failure updates its own quota key. Stored records predating the provider field stay readable. Re-entry uses the admitted tuple for an existing run, with fresh quota checks. Dry-run reports the same order and skips without marking quota or reserving a provider. A refused or failed attempt follows the existing reservation cleanup.

## Call paths

`leg_ref::admit_ref` keeps resolving `--leg` as today. For model-only requests it checks selector syntax and forwards the validated raw model string unchanged. `placement::route_args` places it in the `model_request` carrier on the copied card and calls `Adapter::run` with the existing Python route JSON argv. The Python planner's one call to `plangraph routing-policy provider-order` is a subprocess, because `pg-spawnd` cannot link `plangraph-cli`. Both native route preview and model-based spawn use that path. In `spawn::spawn`, send model-based dispatch through the existing `placement::spawn_adapter` compatibility transport, so its ordered model variants reach the same attempt loop used by direct CLI spawn. Neither `leg_ref` nor `placement` may implement model-group expansion.

Direct Python spawn retains `--model`. In `service.py::_spawn`, one call line at the start of the existing selection, before the `_plan`/pin branches, runs the Rust resolver in `normalize` mode with `{card,model,leg,no_fallthrough,override_reason}`. It returns a card with normalized `model_request` and `model:null` for grouped selectors, or unchanged `card` and `model` for legacy pins. Reuse that `model_request` carrier for route seat lists. For Python MCP route preview, normalize the route card once before the existing service call. Drop the `cli.py` edit: the direct spawn CLI already forwards `args.model` at line 506. In `routing.py` use one native bridge per plan, after guard/ranking computation and before coverage (`routing.py:774–778`). Send the normalized selector, ordered admitted leg facts, structured skip rows and the candidate details. Rust returns reordered leg indices, skip rows with requested model and provider, and a provider attribution table keyed by leg ID in `candidate_details`. The table carries canonical model, requested effort, provider, leg ID and quota key. Route output and the durable plan each carry that table. Each stored `attempts[].leg.id` and `chosen_leg.id` refers to its exact entry. Keep old records readable when the table is absent. Include a structured missing-provider skip for an unbound effort. Pure legacy requests preserve outputs.

The existing Python loop in `service.py::_spawn.execute` owns attempts, reservations, provider failure classification, cleanup and stop conditions. Keep the loop at lines 739–877 unchanged. Rust puts the other admissible providers for the selected model immediately after the first before any ordinary-route fallthrough legs. `no_fallthrough` suppresses ordinary-route fallback while an unqualified grouped request may still try its provider siblings. For that request, transport the original flag in `model_request` as `allow_general_fallback`, feed `no_fallthrough=false` to the existing loop, and let Rust remove unrelated candidates when the original flag was set. This is part of the same normalization call line. Exact-provider or leg-only requests keep their existing restrictions. A named unavailable or provider stop therefore advances to the next eligible provider by the existing stop classification, and an ordinary failed job without a provider stop still terminates (`service.py:837–873`). Existing paired-review coverage and paid-provider audit conditions continue to apply. If a grouped request would require a new override admission, refuse it through the existing gate instead of bypassing it.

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
