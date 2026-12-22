# LE-KEEPER-LIVE-TREE-BEHIND-MAIN

- plan_source. Batch sb5, pipeline-plan-1100 order, 2026-12-21 at 10:33 UTC. Keeper item `plangraph:LE-KEEPER-LIVE-TREE-BEHIND-MAIN` in the supplied order.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 8fcc403d24c4cd614005a8a61096b187426e4a789da27a96cead8a20e112853c
- tree SHA-256. cdcd307e16c0412c98e1aef5b4eb09b6b10e3d48b3307f5e4816bd767b94816a
- evidence_after_deploy. In one announced, authorized window, record effective WorkingDirectory and PYTHONPATH, exact main revision, collapsed owned drop-ins, invocation ID and the close-merged route response.

Implementation follows D-7207. Put new behavior in Rust and retire redundant Python by deletion after its supported callers switch.

## Objective

Run the live keeper from the registered main checkout and detect route drift before accepting a deployment.

## Decision sources

D-5862 and D-5863 govern the deployment source. The tracked unit still points both settings at a proposal checkout at `deploy/systemd/plangraph-keeper.service:7–8`. Expected verbs come from pinned main's `src/plangraph/keeper/api_routes.py` together with handler additions in `src/plangraph/keeper/api.py:53–57`. Identify routes as method and verb pairs.

## State and ownership

The existing Rust deploy transaction owns the candidate drop-in, the previous settings and rollback. Verify a fast-forwarded, registered main checkout before modifying units. Inventory the existing drop-ins and collapse only owned, superseded keeper overrides within the authorized deploy and rollback scope. Compare the pinned candidate's inventory with the exact systemd invocation's actual, registered verbs. Block successful smoke on missing, unavailable or stale inventory.

## Call paths

`rust/plangraph-cli/src/keeper_deploy.rs::smoke` already probes close_merged dry-run. Add route parity in the same smoke and use `rust/plangraph-cli/src/keeper_deploy/startup.rs::verify` to bind it to the newly started invocation. Keep the route reads and comparison inside `route_parity.rs` so the deploy module stays within 400 lines. Recognize a routed authorization, bad-state or evidence response as routing evidence without granting deploy success on unrelated smoke failures.

## Reuse

Reuse existing systemd property readback, `keeper_deploy.rs` rollback and `docs/keeper/main-fast-forward.md` ownership. Build expected routes from the same route constants and imports as the handler at pinned main, through an isolated read-only inventory operation. Never infer an API route from a successful generic health probe.

## Tests

`missing_main_route_rolls_back_keeper` keeps whoami green and drops a method/verb pair from the started invocation. `stale_invocation_inventory_does_not_satisfy_smoke` supplies an earlier record. `candidate_main_route_inventory_passes` covers full match and dry-run close_merged. Test a stale drop-in overriding the two paths. Put the new fixture cases in a child module of the existing smoke integration target so its parent (389 lines) stays within 400 lines.

`stale_drop_in_path_refuses_keeper_deploy` verifies both effective main checkout paths before smoke.

| ID | Rust test | File | Tree status |
| --- | --- | --- | --- |
| X1 | `missing_main_route_rolls_back_keeper` | `rust/plangraph-cli/tests/keeper_deploy_smoke/route_parity.rs` | new |
| X2 | `stale_invocation_inventory_does_not_satisfy_smoke` | `rust/plangraph-cli/tests/keeper_deploy_smoke/route_parity.rs` | new |
| X3 | `candidate_main_route_inventory_passes` | `rust/plangraph-cli/tests/keeper_deploy_smoke/route_parity.rs` | new |
| X4 | `stale_drop_in_path_refuses_keeper_deploy` | `rust/plangraph-cli/tests/keeper_deploy_smoke/route_parity.rs` | new |

## Non-goals

Keep claim, release, decision-fetch and rollback smoke checks. Preserve unrelated operator drop-ins and avoid an applying close-merged probe.

## Acceptance

Run the card command. Use `systemd-analyze verify` for the unit and capture the authorized live evidence in the header. Require merged green CI and one non-writer review.

Resolve each `docs-map.d/<...-fragment>.map` placeholder to the filename derived from its exact source path before implementation. The matching tree row supplies the source and destination (`CONTRIBUTING.md:517`).

## Open questions

- Which readback channel proves live routing? Default proposed: a bounded startup inventory scoped to the exact invocation plus the existing authenticated close-merged dry run. Option: a router-only introspection endpoint if the owner approves a new route.
- Which effective drop-ins may be retired? Default proposed: remove only deploy-owned obsolete overrides after a signed-off inventory. Option: keep valid site overrides and require explicit operator cleanup of conflicting overrides before the announced window.
