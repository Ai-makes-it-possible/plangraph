# REVIEW-MAX-LEGS-MUSE-EMBER-AND-SUBQ

- plan_source. Operator item muse-ember-1.1-max and subq-max are review seats beside Hydrogen high and Kimi K3.1 Pro SHA-256 7aceda185182b1c12c9fb5fa29e17b99f7ff40e6cfd066f2ac0e6f6164eb8646
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 267280268cb2530b0c2edf52a95d2bd0073c0b89bd996c89d25b1bed6f4c392f
- tree SHA-256. 7349676f6030ead7f880cf0d44a380dd84402fb5134caf6242fea1375d7098aa
- evidence_after_deploy. Record authorized served-model probe receipts and one completed live review that used either exact Go Max ID. Capture the catalog/render check. Any live OmniRoute apply requires the routing-registry GO sequence.

## Objective

Register and verify the exact paid Go Muse Ember Max and SubQ Max IDs as eligible review seats.

## Decision sources

- The source title in the sb2 handoff of 2026-12-21 at 10.33 UTC is “muse-ember-1.1-max and subq-max are review seats beside Hydrogen high and Kimi K3.1 Pro”. The header digest covers the UTF-8 title with its trailing newline. The supplied Why, How and Done govern the scope.
- The 2026-12-15 authorization supersedes the earlier exclusion of Max IDs. `configuration/opencode/providers.json:13` and `:14` configure max reasoning on existing free-suffixed aliases. Main commit `2cdacacce` set that effort and does not register the two requested IDs.
- Require exact requested and served IDs, review role, provider plan, context limits and probe result. Store date, tool mode and result in the probe TSV and reason in the registry catalog. Use `catalog/ai-registry.json:3910` provider privacy metadata and the unchanged writer-family exclusion.
- Rank the two admitted candidates with existing benchmark utility inside the permitted routing band (`src/plangraph/planner/routing.py::plan_spawn`). The separate Hydrogen order item supplies precedence between the Hydrogen, Muse and SubQ choices. Register exact Max IDs in that Rust-owned order projection.

## State and ownership

- The catalog owns identities. The OpenCode client configuration enables the same IDs and the registered OmniRoute output is generated. A limited or failed probe records its outcome and keeps the leg ineligible. A subsequent successful probe may enable it via the authorized registry process.

## Call paths

- E1. `rust/pg-spawnd/src/placement.rs::route` supplies the review pool consumed by `plangraph-spawn route --role review` and dispatch. `src/plangraph/spawner/launch_spec.py::build` still resolves IDs from its Python leg list. Require a catalog-backed Rust launch path for the new IDs in the order item or a preceding adapter cutover, and assert an actual fixture child starts with each exact ID. Do not accept a route-only display as launch proof. Inspect the registry renderer outputs and update the actual derived files if the route changes their bytes.
- Depends on REVIEW-ORDER-HYDROGEN-MUSE-SUBQ for Rust-owned review order and admission projection. Serialize catalog and routing documentation edits with the provider-plan cap task.

## Reuse

- Use `tools/registry.py` render and validation tools, `tools/combo-contract.py`, and the recorded-probe pattern in `deploy/omniroute/probes/`. Run `python tools/registry.py render omniroute --check`, `python tools/registry.py check`, `python tools/registry.py validate`, `python tools/combo-contract.py` and the skill's other surface checks before an authorized dry-run or apply.

## Tests

- X1. E1, changed. cargo target review_max_legs::exact_paid_max_ids_are_in_review_pool. Asserts B1's both exact eligible Go IDs next to Hydrogen and Kimi, with the intended Muse/SubQ ordering, family exclusion, a failed probe withholding its leg, and successful fixture launches through the real adapter

## Non-goals

- Do not translate an effort setting or substitute provider into evidence that a requested Max ID served. Keep Python frozen despite the older D-7215 wording in the item.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The fixture verifies both exact eligible Go IDs next to Hydrogen and Kimi, with the intended Muse/SubQ ordering, family exclusion, a failed probe withholding its leg, and successful fixture launches through the real adapter. | X1 |

`cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test review_max_legs`

Map the new Rust sources and tests to the corresponding guide with the source-keyed fragments in the write set, using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`.

## Open questions

- If a provider does not serve an exact requested ID, should the item wait or should the operator amend its scope to a measured alias? Default to wait and surface the failed receipt.
