# LIFT-AND-DEPLOY-LIVE-ACCEPTANCE

- plan_source. pipeline-plan-1112 supplied item contract, D-6826 and D-7457. Source identity SHA-256 7ac1c180d5eb474c9fd1e85866b196635fe75a9ef18a003f6d4a9b4fc60457e2.
- base commit. b1c4eeed2d161168bef9beb39fb09daee0485c49
- card SHA-256. 8f137bb20d648b9243b059a4312af51b2f0a9ac5f868eac9520e767f29e7ad55
- tree SHA-256. acee1eb4317fa136bc9229de94ad68d713f718112c2476c095e1adf90b65b8d8
- evidence_after_deploy. Capture both operator flags and the single authorized gate-lift event with the release and decision references.

## Objective

Verify the operator-authorized gate lift on the deployed Keeper and record its audit evidence.

## Decision sources

D-6826 moved the live gate-lift and merged-open deploy acceptance steps into this item. D-7457 and KEEPER-STATE-DEPLOYED-SETTLEMENT replace the second step with automatic deployment proof on a done item in PR 2. Commits `bd32f2e48` and `143d0e8ea` already implemented and guarded merged-open deploy evidence without force-stale. Commit `d127d0cc9` delivered the graph schema readback path. `docs/og-memory-contract.md:113` records that the schema is applied. That does not itself establish that the Keeper operator flags cleared. The remaining live check uses LIFT-GATE-DOORS and the reviewed LE-KEEPER-OPERATOR-FLAGS-NOT-CLEARABLE implementation spec. No implementation landing under the LIFT-GATE-DOORS trailer exists at this base.

## State and ownership

The router owns the mutation after the existing protected Keeper deploy/restart grant and an operator-origin index row explicitly naming the target gate. The deployed lift door verifies the row and item under its existing transaction. Capture the current flags and event watermark first. If both flags are clear, read and match the existing audited lift instead of repeating the mutation. Missing authority, an absent lift door, conflicting state or missing audit evidence leaves the acceptance pending. A follow-up action may proceed only under the recorded operator grant.

## Call paths

- E1. After deployment and startup readback, use the authorized LIFT-GATE-DOORS batch operation or `plangraph keeper --as router lift-operator-gate` once with the exact protected decision. Compare the before and after `plangraph keeper --as router snapshot --json` and the Keeper event readback across the recorded watermark. `src/plangraph/keeper/store_ops.py:140` supplies the batch path and `src/plangraph/keeper/snapshot_filter.py:149` defines the derived flag. Use the owner's verified implementation contract for the new lift verb and event. Record the resulting revision, audit reference and deploy step in `changelog.d/LIFT-AND-DEPLOY-LIVE-ACCEPTANCE.md`, the only delivery path for this live-only slice.

## Reuse

Use the deployed lift door, authenticated Keeper snapshot and audit, and existing protected decisions index. Preserve the prior graph schema evidence and verify Keeper state separately. Keep deployment acceptance in the settlement packet.

## Tests

Production readback is the acceptance check. This item adds no Rust or Python test file.

## Non-goals

This slice makes no implementation or migration change. Scope is the remaining operator-gate live acceptance, with the original target and authority binding.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| I1 | E1 | For OG-MEM-SCHEMA-APPLY, operator and waits_on_operator both read false and the original authorized lift is present exactly once. | judged: requires a deployed lift door and protected operator answer / exact target and decision match one operator_gate_lifted event and both flags in the snapshot / sanitized release, event and snapshot readback |
