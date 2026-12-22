# W4-CATALOG-SYNC

- plan_source — Supplied item plangraph:W4-CATALOG-SYNC, attended-impl-1108, pipeline-plan-1109, D-3827, D-3828 and D-4295. The approved November routing proposal and its C3 ledger are required inputs.
- base commit — `e7d5c4182`.
- card SHA-256 — 7d0dd768203d298ae4aeb017a7c4022dbbf6ab8ae88c01582fd19993d4c21a63
- tree SHA-256 — 9982ba5cc9dfe723faf14c7a896a5ebca69c04276855493f785f0da324baf09b
- evidence_after_deploy — Retain the accepted C3/probe references, rendered-surface drift results, and the owner-run held-out verdict. Any live apply follows the routing registry GO procedure.

## Objective

Classify every enabled route's prompt-training policy and update all policy readers in one slice while preserving disabled catalog declarations.

## Decision sources

- The supplied item governs catalog hygiene. D-3828 supersedes D-3827 #5 and the general removal advice in `skills/routing-registry/SKILL.md:70` for the rows in this item. Keep existing model and leg identities and set their supported unavailable disposition with a reason, including Console Sonnet, invalid Argon/Muse entries and the OpenRouter free auto-router where they occur. Other OpenRouter direct free model IDs are distinct. Retain prior retirements, including GLM's tombstone and the already withdrawn direct Muse aliases. See `catalog/ai-registry.schema.json:445`, `catalog/ai-registry.json:1079`, `docs/routing.md:320` and `rust/plangraph-cli/tests/omniroute_registry_cutover.rs:87`. The literal Console Sonnet identity in the item does not appear in the base registry. Its current alias or historical source needs confirmation before any declaration is restored.
- Reconcile the evidence with current admission. Terra stays disabled under `docs/routing.md:264` until an approved probe and applicable policy authority support activation. Use the approved C3 rows for DeepSeek and vendor admission and respect the current DeepSeek Pro deny rule at `catalog/ai-registry.json:2567`. SPAWNER-LEG-STATE-FROM-OMNIROUTE owns local expiry removal. Runtime expiry fields still exist at `src/plangraph/planner/legs.py:107` and `src/plangraph/planner/legs.py:393` on this base. Keep their retirement with that owner and recheck the dependency on the implementation base. Keep the installed and restored candidate expiry behavior specified at `docs/specs/OR-REGISTRY-RECONCILE-RUST-PLANNER.md:16` during the port. The gateway registry's `unavailable_until` schema is a separate interface at `catalog/ai-registry.schema.json:454`. See the same planner spec at `docs/specs/OR-REGISTRY-RECONCILE-RUST-PLANNER.md:15` for permanent direct transport exclusions.
- Main's privacy decisions currently read provider and model flags and validate provider evidence. See `tools/registry.py::private_safe`, `tools/registry.py::_check_privacy_evidence` and `catalog/ai-registry.schema.json:151`. D-7207 supersedes the item's November allowance for in-place Python changes. The named pytest target is absent from this base, and the November proposal is not in this checkout.

### Questions before dispatch

- **W1.** Which approved source supplies C3, the exact disabled identities and vendor evidence? **A (default):** supply the approved proposal and C3 rows, current alias mapping, and current probes for promotions. Hold every unverified addition. **B:** supply a newer operator ruling naming the C3 replacements and the release-eligible legs.
- **W2.** Which classification and coverage rule does the approved proposal specify? **A (default):** require a typed route policy for each route with an admitted leg on any serving surface, including direct-only surfaces. Reuse current evidence precedence, treat mixed/unknown routes as ineligible for private use, and preserve current explicit exemptions at their own gates. Derive exact wire values from the approved source. **B:** supply an explicit route-by-route policy and a ruling for any different private admission or coverage. Neither option permits a no-training claim based on absent evidence.
- **W3.** How should the same-slice cutover and absent pytest target be resolved under D-7207? **A (default):** land behavior-preserving Rust ports of the frozen readers as prerequisites, approve the named Rust integration target as the replacement acceptance check, and re-anchor this card on those ports before assigning the atomic cutover. **B:** explicitly approve a staged migration with a compatibility projection, retain the current reader contract during the first slice, and file the reader cutover separately. B changes the item's same-slice acceptance.

## State and ownership

The registry owns declarations, exact route keys, policy and provenance. OmniRoute discovery and its existing availability inputs own runtime availability. A probe failure leaves the declaration in place with its approved disabled reason. An unverified policy supplies no private admission and a failed render supplies no live change. This item adds no state file, lease or cursor. The route field and its reader cutover must agree on the same revision under W3-A. Keep the current downstream boolean contract for clients that still consume the route plan, including the strict false check in `rust/pg-spawnd/src/lab.rs:74`, until a separate approved interface migration.

## Call paths

- The committed route schema rejects undeclared fields at `catalog/ai-registry.schema.json:434`. Put `prompt_training_policy` on the approved route records and declare its approved value set in that schema. Perform the cutover in the Rust successors to catalog validation, clean-route eligibility and the spawner's catalog-derived override path. Their current entry points are `tools/registry.py::main`, `tools/registry.py::private_safe`, `tools/registry.py::_check_privacy_evidence` and `src/plangraph/spawner/service.py:587` through `src/plangraph/spawner/service.py:603`. The SQLite seed and its consumers are a distinct persistent interface today. See `src/plangraph/catalog_data.py:31`, `src/plangraph/routing_support/catalog_schema.sql:56` and `src/plangraph/spawner/catalog_schema.sql:56`. Re-anchor the card to the actual ported readers and their storage adapters before dispatch. The current write set covers the anchored registry, generated projections, and Rust acceptance target, and the frozen Python readers are read dependencies.
- Re-render every affected serving surface through the supported entry points, commit the semantic differences and run the unchanged registry, combo and client-sync checks. The model table currently lives at the renderer default in `tools/registry.py:195`. Managed OpenCode and OpenHands client declarations follow `skills/routing-registry/references/file-map.md:70`. Unchanged outputs need no rewrite. Refresh the operator documentation and the release note when the approval and cutover are complete.

## Reuse

Drive the existing catalog resolver and admission behavior through their public interfaces. `tools/registry.py::resolve_leg`, `tools/registry.py::gateway_legs` and `tools/registry.py::private_safe` are parity references for the Rust ports. They are callable through the existing renderer or checker CLI from a Rust integration test, with the existing renderer launcher in `rust/plangraph-cli/tests/omniroute_registry_cutover.rs::render`. Use the existing per-route `unavailable_legs` gate and keep the order of unaffected legs. Use the existing GO procedure for any live change.

## Tests

| ID | Test | File | Label | Entry point and expected failure on base |
| --- | --- | --- | --- | --- |
| E1 | `enabled_routes_have_prompt_training_policy` | `rust/plangraph-cli/tests/omniroute_registry_cutover.rs` | new | Exercise the checked-in registry and published surfaces through the public checker and renderer. Every route in the approved enabled set has a schema-valid policy. A fixture with missing or invalid policy fails validation. On base, the enabled routes have no policy field. |
| B1 | `disabled_catalog_declarations_stay_out_of_serving_routes` | `rust/plangraph-cli/tests/omniroute_registry_cutover.rs` | new | Drive the public resolver/render on approved retained disabled identities and one usable neighboring leg. The declarations remain in the registry with reasons, none is admitted on any serving surface, and the usable leg still resolves. Use the approved inventory as the fixture authority. On base, the complete approved retained-and-gated inventory is absent. |
| X1 | `route_training_policy_drives_private_admission` | `rust/plangraph-cli/tests/omniroute_registry_cutover.rs` | new | Call the ported public checker and spawner route/override entry points with known non-training, training, mixed, and unknown fixtures. Remove or contradict a legacy flat flag where the ported interface permits it. Assert the approved canonical policy drives admission, old exemptions stay bounded, and a disabled fallback cannot authorize private work. On base, changing route policy cannot control those readers. |

D-4295 acceptance is separate. After the writer reports done, the owner first checks the held-out practice on main. A fresh non-writer, non-Claude family writes the check from the card outcome and the public interface, retains it in plangraph-data until acceptance, and hands the result to the owner for independent execution. Its hidden implementation is outside the card and repository tree.

## Non-goals

Keep historical declarations, benchmark evidence, route IDs, existing approved exemptions and unaffected route order. Keep live gateway state under discovery/GO ownership. Python stays frozen in this item. The draft requires W1–W3 answers and the Rust port paths before it can be used as a writer brief.

## Acceptance

With W1–W3 resolved, run the card's Rust integration target after re-anchoring, require the committed renders to match and run the D-4295 owner-held check. The Rust target is a proposed replacement for the absent pytest file and needs W3 approval.
