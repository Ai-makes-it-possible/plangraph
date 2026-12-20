# GEMINI-AI-PRO-TRIAL-LEGS-VIA-OMNIROUTE

plan_source: Keeper digest, D-7215 and the routing-registry workflow. The same-family rule still applies to every review seat.

base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a

card SHA-256: 392c0bcde9dd37e7734d570128b77aa4b95fd19630f07162ecba804c4fecf388

tree SHA-256: 933678e05904fdd9b7cbc23ce1fa3411d73767bd7c527face320d571b7f5f685

evidence_after_deploy: Record sanitized probe results per leg on each intended gateway. After operator GO, read back combo drift and one eligible AGY-unavailable routing trace for each role.

## Objective

Offer the two verified Gemini AI Pro trial legs alongside AGY for eligible Gemini implementations, reviews and research.

## Decision sources

The Keeper digest records the owner's trial-access instruction. D-7215's decision log also records the Hydrogen-high, Muse, SubQ review-order instruction and the subsequent Rust port requirement. Apply the trial fallback to the current protected review policy without reintroducing the Python-edit permission. catalog/ai-registry.json is the canonical model/provider/route data under D-2038. Use provider key and connection identifier gemini-ai-pro and canonical served refs gemini/gemini-4-neon and gemini/gemini-4-hydrogen. The registry leg keys carry the trial provider identity even though the gateway model prefix is gemini. tools/registry.py::resolve_leg and gateway_ref distinguish provider lookup and wire names. Carry a connection-qualified trial reference into generated combos and preserve gemini-prefixed served identities as response evidence. The canonical provider name and outgoing model namespace must not be reverse-resolved from a response model string. Prove the gateway actually selects the trial connection. A successful response on the ordinary Gemini API connection is insufficient. Model family is gemini for admission and review diversity. Auth stays in the existing gateway connection and never appears in repo, rendered clients, test output or evidence. Take context, tool and data-training eligibility from checked evidence. Unknown privacy or capability gets the current restrictive default.

## State and ownership

Keep AGY subscription and the trial connection's availability and quota independent. Reuse the probe ledger record with measured status and expiry. A failed or unavailable leg remains declared and gated. Quota exhaustion cannot admit a paid alternate merely because the served model prefix is the same. Keep active ordering and per-role eligibility declarative in the registry. Add one native projection from canonical data into the actual planner's Leg contract, including provider identity, model family, tool evidence, role scope and protected availability. The existing frozen planner entry gets one native invocation line for the replaced registry/fallback projection. Retain general policy, family and private-card filtering through the normal planner entry.

## Call paths

Use the existing active registry render and registration path. Place eligible trial alternatives inside Gemini fallback after the corresponding AGY leg, preserving the cross-family order and tier ordering for the general route. Resolve through the existing production gateway-capable harness adapter with exact provider and served identity. Implement and research select through their normal candidate pools. Review inserts both alternatives beside agy-gemini-4-hydrogen-high without creating a second Gemini family seat or changing required review slots. The owner-map fallback uses the same ordered candidates. Publish generated combos and only the active generated client surfaces changed by the sanctioned render. Follow routing-registry apply dry-run, GO and readback.

## Reuse

Use src/plangraph/planner/legs.py::load_legs, review_route_pool and research_route_pool for the seam under the existing CLI, src/plangraph/planner/route_policy.py::review_priority and has_repository_review_tools for repository review, and rust/plangraph-cli/src/probe_ledger.rs::run for deployment evidence. Keep a single resolver for aliases. Move provider-qualified OmniRoute reference rendering to the native projection at the existing registry entry, with one Python invocation line. A gateway that cannot confirm an unambiguous connection-qualified request keeps the corresponding leg gated.

## Tests

- omniroute_registry_cutover::gemini_trial_routes_use_verified_trial_connection renders both gateway legs, exercises the built route entry for implement, review and research, and verifies AGY healthy/unavailable, individual trial failover, trial quota exhaustion and two independent provider bookings with the same served ref.
- omniroute_registry_cutover::gemini_trial_preserves_review_family_and_privacy_rules uses a Gemini writer, a non-Gemini writer and a sensitive fixture. A Gemini reviewer cannot discharge Gemini writer diversity, a missing tool proof excludes repository review, and unavailable trials leave eligible existing fallbacks intact.

## Non-goals

Changing seat count, enabling unrelated models or recording gateway auth material is outside scope.

## Acceptance

Run the card command and all affected renderer checks from the routing-registry skill. Two sanitized served receipts must identify the expected connection and model before enabling either leg. Both variants must be available through the normal role routes when eligible and removed from candidates when gated.
