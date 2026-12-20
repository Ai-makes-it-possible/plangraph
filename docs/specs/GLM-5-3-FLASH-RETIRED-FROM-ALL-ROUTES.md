# GLM-5-3-FLASH-RETIRED-FROM-ALL-ROUTES

plan_source: Keeper digest, D-7190 and D-3828, with retirement already partially present at 92853145.

base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a

card SHA-256: 38fad2fd3d3e9ae4de6f2e693c3a52bcea9405e727dc80eb5f30ec500a3db678

tree SHA-256: 4f50dd0dc62b03b8f183012065dee3f22d7cf4d1b5188d929d4921ee3337971f

evidence_after_deploy: After approved rollout, compare both gateway route surfaces with the generated retired IDs and query an implement and review route using fixture policy.

## Objective

Keep historical GLM Flash records for traceability while excluding every spelling from live and required routes.

## Decision sources

D-7190 retires the model and D-3828 (router/DECISIONS.md rule 4.03) keeps disabled declarations. src/plangraph/planner/legs.py:153 and :209 already disable the free and subscription IDs. REVIEW_REQUIRED already names Muse and SubQ. catalog/ai-registry.json:3837 denies plan availability for the Go variant. The pinned route at :5136 remains declared. At base it occurs in `omitted` at deploy/omniroute/combos.json:51 and is absent from `retired`. `tools/registry.py::render_models_doc` iterates declared routes without a per-route visibility flag, so the generated guide still shows the entry at deploy/omniroute/clients/models.md:81. The pinned gateway alias is also still selectable in the root template at configuration/opencode/providers.json:80. src/plangraph/routing_support/opencode_overlay.py merges that template into the installed client.

## State and ownership

Keep the disabled model, leg, provider limit and direct client rows under D-3828. Remove only the pinned combo declaration from catalog `routes`, carry every existing entry from tools/registry.py::OMNIROUTE_RETIRED_IDS in its current order into `policy.omniroute_retired_ids`, and append the pinned GLM combo ID exactly once. The retired array takes IDs from that catalog field exclusively. Reject duplicates or overlap with active route IDs. The removal drops the generated guide row, and the catalog tombstone makes the old combo appear under `retired` instead of `omitted`. Keep the canonical disabled role/leg records as the history. Cover case-folded model IDs and canonical provider aliases from tools/registry.py::resolve_leg and gateway_ref. Include the direct OpenCode aliases and the historical free spelling in the invariant. A fresh render cannot expose any of them as available on an active combo or a client list. Historical rows and tombstones can contain the IDs. Preserve installed client disable flags, never replace them with an active model entry, and leave the existing Muse substitution and unrelated GLM model IDs eligible.

## Call paths

Port tools/registry.py::render_omniroute to `plangraph registry-omniroute render` in rust/plangraph-cli/src/registry_omniroute.rs. It reads one registry JSON object on stdin and prints the existing combos object on stdout. Replace the Python function body with exactly one checked subprocess call and JSON return using the existing port envelope. Delete the Python retirement constant and the replaced renderer body in that port. Register the verb in capabilities.toml. Other surface renderers consume the shortened catalog as before. Remove the active pinned model under the OmniRoute provider in configuration/opencode/providers.json and keep the disabled direct-model entries. The native renderer and catalog retirement field land before GEMINI-AI-PRO-TRIAL-LEGS-VIA-OMNIROUTE extends that renderer. Keep the apply dry-run before operator GO.

## Reuse

Preserve the existing combo output ordering and shape, guard predicates in tools/registry.py::gateway_legs and floor_route_legs, context clamping, canonical provider ref, the distinction between legless and omitted routes, D657 opt-ins and optional timeout/context fields in the Rust port. Move combo-specific behavior and retain existing helpers required by other renderer surfaces. The Python CLI and direct native command delegate to one Rust renderer. Existing Rust tests invoke both entries and compare public output. Keep model-specific retirement distinct from family-level routing.

## Tests

- omniroute_registry_cutover::retired_glm_flash_absent_from_every_servable_surface runs the real renderers, checks active output by structured row, and asserts the pinned ID still renders as retired. Require the model-guide and root template cases to fail at base. Assert the same rendered JSON through the legacy command and native command, including a positive control for an unaffected combo and a separate declared-but-unservable route.
- omniroute_registry_cutover::retired_glm_flash_never_satisfies_a_review_or_writer_slot drives writer and review resolution and checks direct client disable flags plus Muse positive control.

## Non-goals

Retiring the GLM family and reviving legacy or superseded slots are outside scope.

## Acceptance

Run the card command and the other routing-registry render checks from the skill. Verify an authorized apply dry-run would prune the tombstoned route and produce zero servable retired aliases.
