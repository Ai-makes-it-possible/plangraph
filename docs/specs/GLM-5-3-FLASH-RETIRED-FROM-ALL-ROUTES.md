# GLM-5-3-FLASH-RETIRED-FROM-ALL-ROUTES

plan_source: Keeper digest, D-7190 and D-3828, with retirement already partially present at 92853145.

base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a

card SHA-256: b9fdaaed7c487a9333f420df77ac96d85114150ac665de664170e7d4864f54d0

tree SHA-256: 6056c2b92dd048dd8fbe2f6046237131cd5639f4ee0a790153776d6d50621a38

evidence_after_deploy: After approved rollout, compare both gateway route surfaces with the generated retired IDs and query an implement and review route using fixture policy.

## Objective

Keep historical GLM Flash records for traceability while excluding every spelling from live and required routes.

## Decision sources

D-7190 retires the model and D-3828 (router/DECISIONS.md rule 4.03) keeps disabled declarations. src/plangraph/planner/legs.py:153 and :209 already disable the free and subscription IDs. REVIEW_REQUIRED already names Muse and SubQ. catalog/ai-registry.json:3837 denies plan availability for the Go variant and :5136 keeps the pinned retired route for removal of the old live combo. The older How naming Python order and policy changes is partly settled. At base deploy/omniroute/clients/models.md:81 still renders the pinned route in the OpenCode guide.

## State and ownership

Use explicit catalog model/leg retirement and route gates as the owner of rendered eligibility. Retain the currently retired pinned ID and its apply tombstone. Cover case-folded model IDs and canonical provider aliases from tools/registry.py::resolve_leg and gateway_ref. Include the direct OpenCode aliases and the historical free spelling in the invariant. A fresh render cannot expose any of them as available on an active combo or a client list. Historical rows and tombstones can contain the IDs. Preserve installed client disable flags, never replace them with an active model entry, and leave the existing Muse substitution and unrelated GLM model IDs eligible.

## Call paths

Bring the registry-rendered combinations, IDE, OpenHands, LiteLLM and model guide into agreement through the sanctioned renderer. Where the guide still lists the historical pinned entry, use its existing generated surface visibility controls and preserve the retired combo output. Check the current planner writer, review, required seats and fallback resolution through the production CLI. The base disabled declarations should already pass. Remove the retired route from emitted client documentation through its existing client surface settings while retaining the tombstone. Land the retirement assertion independently of the Gemini trial projection, or serialize both catalog edits on the same writer. Keep the apply dry-run before operator GO.

## Reuse

Use the catalog limits and client-bound controls, the current tombstone output, and the Rust public renderer fixtures in rust/plangraph-cli/tests/omniroute_registry_cutover.rs. Keep model-specific retirement distinct from family-level routing.

## Tests

- omniroute_registry_cutover::retired_glm_flash_absent_from_every_servable_surface runs the real renderers, checks active output by structured row, and asserts the pinned ID still renders as retired. Require the public model guide case to fail at base.
- omniroute_registry_cutover::retired_glm_flash_never_satisfies_a_review_or_writer_slot drives writer and review resolution and checks direct client disable flags plus Muse positive control.

## Non-goals

Retiring the GLM family and reviving legacy or superseded slots are outside scope.

## Acceptance

Run the card command and the other routing-registry render checks from the skill. Verify an authorized apply dry-run would prune the tombstoned route and produce zero servable retired aliases.
