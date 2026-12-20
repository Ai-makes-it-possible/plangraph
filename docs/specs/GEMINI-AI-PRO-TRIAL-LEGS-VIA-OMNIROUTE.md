# GEMINI-AI-PRO-TRIAL-LEGS-VIA-OMNIROUTE

plan_source: Keeper digest, D-7215 and the routing-registry workflow. The same-family rule still applies to every review seat.

base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a

card SHA-256: 314b729084d709f7ae344f7fe004e97b8c34ca7f5bdc9474b6e6b35e99847cad

tree SHA-256: 961d527383aa4f551566183cbd8dae9c9a15b388ecc4f3cbfd9c1bfb76b685f0

evidence_after_deploy: Record sanitized probe results per leg on each intended gateway. After operator GO, read back combo drift and one eligible AGY-unavailable routing trace for each role.

## Objective

Offer the two verified Gemini AI Pro trial legs alongside AGY for eligible Gemini implementations, reviews and research.

## Decision sources

The Keeper digest records the owner's trial-access instruction. D-7215's decision log also records the Hydrogen-high, Muse, SubQ review-order instruction and the subsequent Rust port requirement. Apply the trial fallback to the current protected review policy without reintroducing the Python-edit permission. catalog/ai-registry.json is the canonical model/provider/route data under D-2038. Use provider key and connection identifier gemini-ai-pro and canonical served refs gemini/gemini-4-neon and gemini/gemini-4-hydrogen. The registry leg keys carry the trial provider identity even though the gateway model prefix is gemini. tools/registry.py::resolve_leg and gateway_ref distinguish provider lookup and wire names. Carry a connection-qualified trial reference into generated combos and preserve gemini-prefixed served identities as response evidence. The canonical provider name and outgoing model namespace must not be reverse-resolved from a response model string. Prove the gateway actually selects the trial connection. A successful response on the ordinary Gemini API connection is insufficient. Model family is gemini for admission and review diversity. Auth stays in the existing gateway connection and never appears in repo, rendered clients, test output or evidence. Take context, tool and data-training eligibility from checked evidence. Unknown privacy or capability gets the current restrictive default.

## State and ownership

Keep AGY subscription and the trial connection's availability and quota independent. Reuse the probe ledger record with measured status and expiry. A failed or unavailable leg remains declared and gated. Quota exhaustion cannot admit a paid alternate merely because the served model prefix is the same. Keep active ordering and per-role eligibility declarative in the registry. Project catalog-backed Leg rows, immutable provider identity and writer/review order deltas in Rust. The row IDs are `gemini-ai-pro-hydrogen` and `gemini-ai-pro-neon`, harness `opencode`, family `gemini`, tier `trial`. Launch model refs address the qualified trial connection. The graph of transport and account state stays keyed by the qualified IDs. Treat the bare gemini-prefixed model as response evidence only. Retain the existing sensitive-card, family and review seat policies.

## Call paths

At src/plangraph/planner/legs.py:346 replace the existing default Sol substitution assignment with exactly one native invocation and mechanical JSON-to-Leg binding. Invoke `plangraph registry-route planner-defaults --registry FILE --json`, with the catalog path anchored to the installed planner repository root, and pass a single JSON object on stdin containing `default_legs` as existing Leg rows, `sol_default` as the already adjusted Sol row, `plain_sol_id`, `writer_order` and `review_order`. Rust applies the existing Sol substitution, adds both validated rows, and emits one JSON object with `default_legs`, `writer_order` and `review_order`. Rebind those three module globals to immutable tuples on that one Python line. Existing caller tuple identity, Sol behavior, EXPLICIT_LEGS and the already-built role-neutral READINESS_LEGS remain compatible. For every existing Gemini anchor, preserve the non-Gemini relative order. Insert Hydrogen then Neon immediately after the Hydrogen-high anchor in WRITER_ORDER and REVIEW_ORDER. Keep the native slots and writer-family fences. Resolve through the existing production gateway-capable harness adapter with exact provider and served identity. Implement and research select through their normal candidate pools. Review inserts both alternatives beside agy-gemini-4-hydrogen-high without creating a second Gemini family seat or changing required review slots. The owner-map fallback uses the same ordered candidates. Publish generated combos and only the active generated client surfaces changed by the sanctioned render. Follow routing-registry apply dry-run, GO and readback.

## Reuse

Use src/plangraph/planner/legs.py::review_route_pool and research_route_pool and src/plangraph/planner/routing.py::plan_spawn for actual candidate consumption. src/plangraph/planner/route_policy.py::opencode_repository_review has an explicit allowlist, so carry its existing checks into `plangraph registry-route opencode-review-tools --registry FILE --json`. Replace that predicate with a single checked subprocess/JSON return in a separate port commit. Read the existing leg ID, harness and tool mode, preserve all currently admitted IDs, and admit the two trial IDs for repository review only with a current positive tool proof and the declared matching provider. Use rust/plangraph-cli/src/probe_ledger.rs::run for evidence. Depend on GLM-5-3-FLASH-RETIRED-FROM-ALL-ROUTES for the one authoritative Rust `registry-omniroute render` and its compatibility wrapper. Extend rust/plangraph-cli/src/registry_omniroute.rs for connection-qualified combo refs and invoke that Rust verb directly in the card check. This item makes zero changes to tools/registry.py. A gateway that cannot confirm an unambiguous qualified request keeps the leg gated.

## Tests

- omniroute_registry_cutover::gemini_trial_routes_use_verified_trial_connection renders both gateway legs, exercises the built route entry for implement, review and research, and verifies AGY healthy/unavailable, individual trial failover, trial quota exhaustion and two independent provider bookings with the same served ref.
- omniroute_registry_cutover::gemini_trial_preserves_review_family_and_privacy_rules uses a Gemini writer, a non-Gemini writer and a sensitive fixture. A Gemini reviewer cannot discharge Gemini writer diversity, a missing tool proof excludes repository review, and unavailable trials leave eligible existing fallbacks intact.

## Non-goals

Changing seat count, enabling unrelated models or recording gateway auth material is outside scope.

## Acceptance

Run the card command and all affected renderer checks from the routing-registry skill. Two sanitized served receipts must identify the expected connection and model before enabling either leg. Both variants must be available through the normal role routes when eligible and removed from candidates when gated.

### Open for implementation

The protected-base Python bridge validator at rust/pg-policy/src/line_policy/port_invocation.rs::validate has no module-level assignment envelope for the Leg tuple binding. The Rust test must check that the approved expression does only bounded subprocess I/O, JSON serialization of the existing inputs, deserialization, and typed Leg/tuple construction from the returned rows. Add a narrowly matched `registry-route planner-defaults` adapter form with Rust gate tests and obtain the normal protected gate authorization for that change before the dependent one-line port commit. D-7207 remains in force. Avoid a Python edit exception, generated Python code or an unvalidated adapter.
