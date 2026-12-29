# DATA-NO-CODE-S4-OPS-INSTALLERS-REGRESSION-1

- plan_source. Operator-supplied item plangraph:DATA-NO-CODE-S4-OPS-INSTALLERS-REGRESSION-1 in the spec-af-2 brief (priority 9, high review). SHA-256 848d48430b54de2b1f6d1ca4e597a424079d57ff2da0e1ad7a43b42646f5394a (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. 7cc150439ea6e4bea6f842bbd78d372760c507b16a2802bb1a1151b82a1b2229
- tree SHA-256. f8b828968739d9cf9e439a96a65bbb037e8f95fedabb217c0e4a685514abd196
- evidence_after_deploy. At the retirement boundary record an exact data main revision with zero tracked files under router/ops and zero remaining router/bin shell scripts, plus a timestamped target-computer installer apply and check proving the retired behaviors. Keep computer identity in deployment evidence.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Make installer retirement proof fail when legacy files still exist even if deployment succeeded.

## Decision sources

The original S4 ops-installer specification inventories the intended components. Its false close is described in the brief. `rust/plangraph-cli/src/setup.rs::run_selected` is the existing installer entry. `setup_fleet.rs::run` supplies per-component apply and check evidence.

## State and ownership

Implement a read-only `data-ops-retirement` setup check taking the data checkout, the exact main commit and the existing installer receipt as evidence. List tracked paths from the pinned Git tree, including symlinks and files with mode without execute. Identify remaining shell commands under router/bin by shell suffix or shell shebang. Require a complete tree scan and an apply/check receipt with time, deployed revision, target identity and matched install components. Return separate evidence results and fail on either gap. Emit counts and safe relative legacy paths. Keep the initial false-close regression fixture synthetic. Use this check as the close evidence for retirement. Inventory, port or retire each remaining path under the original S4 spec in the existing plan chain, with one writer active at a time.

## Call paths

- E1. `setup.rs::run_selected` → retirement check against a pinned data tree and `setup_fleet.rs` apply/check receipt.

## Reuse

Reuse setup results and the original install plan. Validate through a local temporary Git fixture.

Add the source-to-document mapping named in each new docs-map tree row.

## Tests

- X1. E1, changed. cargo target setup_contract::installer_receipt_cannot_close_retirement_while_legacy_files_remain. Asserts B1's result. Give the gate a successful apply receipt and a tree with legacy files. Assert failure. Also test zero paths with missing receipt, unreadable ref, and complete positive evidence.

## Non-goals

The data repository is outside this checkout. This first slice installs the proof gate and leaves external removals to the chain.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Deployment alone cannot satisfy retirement. Both a clean tracked inventory and installer evidence are required. | X1 |

## Proposed follow-up items

Propose DATA-OPS-INVENTORY-AND-RETIREMENT for the per-path OOM, watchdog, MCP, delegation and timer dispositions in the original spec. Retire each wrapper only after verified replacement behavior. Record the final zero counts and installer run with the new check.

The card's check command passes.
