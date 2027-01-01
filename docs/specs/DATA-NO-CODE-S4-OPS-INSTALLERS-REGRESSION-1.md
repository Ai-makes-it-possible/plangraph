# DATA-NO-CODE-S4-OPS-INSTALLERS-REGRESSION-1

- plan_source. Operator-supplied item plangraph:DATA-NO-CODE-S4-OPS-INSTALLERS-REGRESSION-1 in the spec-af-2 brief (priority 9, high review). SHA-256 848d48430b54de2b1f6d1ca4e597a424079d57ff2da0e1ad7a43b42646f5394a (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. 594bf48819e53d230f1b9e23031ae02db593173e779a83a85f8f0d687c88e54d
- tree SHA-256. 41da6fb70a4fd7e74dedd81aa9b3311f3f647afd456219467c3ce3fe02b4d7b7
- evidence_after_deploy. At the retirement boundary record an exact data main revision with zero tracked files under router/ops and zero remaining router/bin shell scripts, plus a timestamped target-computer installer apply and check proving the retired behaviors. Keep computer identity in deployment evidence.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Make installer retirement proof fail when legacy files still exist even if deployment succeeded.

## Decision sources

The original S4 ops-installer specification inventories the intended components. Its false close is described in the brief. `rust/plangraph-cli/src/setup.rs::run_selected` is the existing installer entry. `setup_fleet.rs::run` supplies per-component apply and check evidence.

## State and ownership

Dispatch `plangraph setup check --component data-ops-retirement --data-checkout DIR --data-main FULL_SHA --receipt FILE --installed-component NAME --deployed-revision FULL_SHA` explicitly in `setup.rs`. The parser in `main.rs` accepts the five required flags, rejects duplicates and rejects these flags for other components. The proof command needs no setup-manifest component. Read the supplied pinned commit with Git, require equality with that checkout's local `refs/remotes/origin/main` object, and count tracked files and symlinks under `router/ops` plus shell files under `router/bin`. Inspect blobs for shell shebangs regardless of execute bit, and count shell suffixes regardless of contents. Treat unreadable objects or ambiguous inputs as unavailable proof.

Add optional `--receipt FILE --deployed-revision FULL_SHA` to real `setup apply`. Both flags are required together, and receipts require an explicitly selected fleet component. Use `setup_components::run` to read the canonical target identity and actual component applicability. Require the supplied revision to equal the active `ReleaseReceipt::activated_head` and verify the invoked binary’s digest against that local receipt for plangraph, as in release readback. A missing release receipt, out-of-scope component or existing output file fails receipt issuance. After successful apply, run the same component in check mode. Only after both succeed, atomically write schema-1 JSON with UTC RFC3339 apply and check times, full deployed revision, canonical target ID, and the component name with normalized apply and check success outcomes. Read those outcomes from the real setup result, with `setup_fleet.rs` supplying normal component evidence. Refused, dry-run and partial results never produce a success receipt. In retirement proof require one receipt for the last installer component in the reviewed retirement inventory, supply that component as `--installed-component NAME`, and verify it matches the registered fleet inventory and receipt. Require the receipt revision to equal the supplied deployed revision and its target to equal the local setup identity. Running proof on the same host reproduces the original false-close check without contacting it from another computer. Keep the inventory's per-path proof obligations in the follow-up retirement item. Report inventory and installer evidence independently and fail if either is deficient. Emit counts and safe relative paths.

## Call paths

- E1. `setup.rs::run_selected` → retirement check against a pinned data tree and the receipt written by its apply/check path.

## Reuse

Reuse setup results and the original install plan. Validate through a temporary Git checkout and synthetic setup results.

Add the source-to-document mapping named in each new docs-map tree row.

## Tests

- X1. E1, changed. cargo target setup_contract::installer_receipt_cannot_close_retirement_while_legacy_files_remain. Asserts B1's result. Give the gate a successful apply receipt and a tree with legacy files. Assert failure. Also test zero paths with missing receipt, unreadable ref, mismatched component and revision, failed check after successful apply, dry run, and complete positive evidence. Drive real CLI parsing and the receipt writer as well as the proof reader.

## Non-goals

The data repository is outside this checkout. This first slice installs the proof gate and leaves external removals to the chain.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Deployment alone cannot satisfy retirement. Both a clean tracked inventory and installer evidence are required. | X1 |

## Proposed follow-up items

Propose DATA-OPS-INVENTORY-AND-RETIREMENT for the per-path OOM, watchdog, MCP, delegation and timer dispositions in the original spec. Retire each wrapper only after verified replacement behavior. Record the final zero counts and installer run with the new check.

The card's check command passes.
