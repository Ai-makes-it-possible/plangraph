# LE-CLOSE-MERGED-NO-PATH-FOR-UNIT-HELD-OFF-BY-DECISION

- plan_source. pipeline-plan-1112 supplied item contract and D-7457. Source identity SHA-256 f3a93fe6630c35260539df5aaedcf144b0dee9ae44b4a543e01bf47defb14696.
- base commit. b1c4eeed2d161168bef9beb39fb09daee0485c49
- card SHA-256. 77eaff25f26cc4c76c444b0e0ba68d5a0acda507d10ccbdc7a4bb74800a1c2a8
- tree SHA-256. ce20b4390db25931da15a9629710a7ca20e1c3a71b8956dc2eb66cd20e9e2dd6
- evidence_after_deploy. Record the verified current decision and exact pair, or the observed protected lifted or retired disposition.

## Objective

Record a protected deployment decision hold against the exact host and unit obligation it names.

## Decision sources

The historical hold used D-6958, D-7010 and D-7014. D-7457 makes holds irrelevant to merge-to-done and moves their enforcement to deployment settlement. KEEPER-STATE-DEPLOYED-SETTLEMENT owns hold settlement and its audit events in PR 2. Main's `52455d0cf` and `911d97469` supply unit activation and local hold projection. `rust/plangraph-cli/src/merge_close/deploy_scan.rs:152` tests a local owner-hold display and is not a protected decision verifier. Reuse the protected decision adapter at `src/plangraph/keeper/evidence_decisions.py:410`. The earlier reviewed spec at `ac3f68330` scoped the receipt to exact pairs. Carry that requirement forward.

## State and ownership

A structured active operator decision at the pinned protected revision must explicitly name a canonical normalized unit, enrolled host or configured host alias and the hold disposition. A hold record binds item, epoch, landing set, normalized pair, decision ID and decision-source revision. The normalizer accepts exactly the verified pair and only while the decision remains current. An unrecognized decision or scope, local kill switch, broad note, mismatched unit, superseded/withdrawn row, expired scope or confirmed activation is never proof. Ambiguous historical prose requires a protected amendment. Do not fabricate a deploy evidence row. A valid hold suppresses pending for that pair; independently required Live checks still need actual witnesses. Keeper reports unavailable decision coverage as such and keeps the last known evidence visible. All held items remain done with holds and no overdue obligations. A confirmed withdrawal of a hold used in settlement moves the affected deployed item to done and restores that unit duty. A subsequent verified installation that contains the landing, equal or descendant, may settle it again. Unreadable hold state or failing unit health alone does not move deployed to done.

## Call paths

- E1. Implement a Rust protected hold reader on the frozen deployment observation path alongside `rust/plangraph-cli/src/keeper_policy/refresh_preview/release.rs:20`. Extend the existing protected decision snapshot boundary at `src/plangraph/keeper/store_context.py:753` through the native adapter. Parse and authorize the typed field against the already-pinned decision book outside the writer lock. Use the same result for dry-run and apply. Recheck item, epoch, landing set, pair and decision generation at commit. KEEPER-STATE-DEPLOYED-SETTLEMENT writes its `deployment_hold_recorded` event in the same transaction. Add normalized representation to the deployment observation, not an independent deployment store.
- E2. Surface hold authority and revision in the governing deployment list and CLI/report rendering through `rust/plangraph-cli/src/merge_close/deploy_scan.rs:152`. Keep local `owner_hold` as its own display class. Route canonical feeder controller holds through this path. A unit retired on main has no outstanding install duty and a hold on it is retained only as history. Before evaluating the historical ROUTE-ORDER-D6804 case ask the protected decision reader whether D-7010 is still active and exact for the unit and host. If retired or lifted, report that disposition.

## Reuse

Reuse the protected decision book and supersession index at `src/plangraph/keeper/evidence_decisions.py:89` and `src/plangraph/keeper/evidence_decisions.py:528`, native frozen release observation, manifest aliases and existing pair report renderer. No Python code or change to the operator decisions repository in this implementation.

## Tests

- X1. E1, changed. cargo target keeper_deploy_hold::decision_hold_binds_exact_pair_and_never_proves_live. Asserts B1's active, absent, mismatched, superseded and withdrawn scope cases with real deployment reconciliation.
- X2. E2, changed. cargo target keeper_deploy_hold::decision_hold_and_local_owner_hold_have_distinct_readback. Asserts B2's preview and stored deployment evidence, held-only result, resumed obligation and retired unit.

| Check | Test file | Marker |
| --- | --- | --- |
| X1 | `rust/plangraph-cli/tests/keeper_deploy_hold.rs` | changed check, new Rust test |
| X2 | `rust/plangraph-cli/tests/keeper_deploy_hold.rs` | changed check, new Rust test |

## Non-goals

The governing spec owns closing a merge and real deployment proof. Hold evidence never bypasses review or required checks, fabricates a release or enables a disabled unit.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Only a verified protected decision suppresses its exact pair. An unmet Live obligation still prevents deployed. | X1 |
| B2 | E2 | The list shows the actual hold and reason, distinguishes it from local owner hold and updates after withdrawal. | X2 |
| I1 | E2 | Production report shows an applicable decision hold with the correct unit/host, or its proven lifted/retired disposition. | judged: the decision may already have expired / authoritative reader supplies the current disposition after rollout / sanitized decision and pair fields |

## Questions

- Q1. How should the protected decision row express a typed hold? Default is a named field `Deploy-Hold` with explicit host, unit and optional expiry, validated using the existing decision book. Alternatively extend the typed protected decisions index with the same fields. Legacy prose gains effect only after an authorized structured amendment.
