# SPAWND-IMPLEMENT-FINDINGS-SPLIT

- plan_source. sb1 item contract from the attended batch order, D-7334, D-7335, D-7207 and owner valve D-7358. SHA-256 df5fca7cac4034829f54df58226dad8085a598b5c892558616587304ea52d683
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. bc0e4fd7cc2208ec263baf52c403e9ebe1959f7d1093ab24c3f472d3a592c7ae
- tree SHA-256. 56c8ebbb47f2d4184d61bdbff260c41528de10d1d9142f88db64aa60336f45bd
- evidence_after_deploy. Retain the three-group Rust fixture receipt and the Python test replacement lineage when cleanup is authorized.

## Objective

Dispatch implement findings as Rust-managed fixer groups that each inherit the admitted placement.

## Decision sources

The source digest covers this UTF-8 contract locator, without a trailing newline.

> SPAWND-IMPLEMENT-FINDINGS-SPLIT — Dispatch implement findings as Rust-managed fixer groups that each inherit the admitted placement. D-7334, D-7335, D-7207 and owner valve D-7358

- D1. Resolve the global threshold and tighten it by trusted project/phase configuration, as in `src/plangraph/settings.py::fixer_threshold` and `admit_fixer_threshold`. Never take a threshold directly from the untrusted card. A selected malformed policy refuses before child launch.
- D2. Use `src/plangraph/routing_support/fixer.py::split_findings` as the grouping oracle: overlap components and deterministic balancing preserve related findings and input order on ties. The global 6 and phase 4 case with independent findings gives three groups of four. Preserve existing single-group rendering, role filtering and the writer result envelope of `src/plangraph/spawner/seat_spawn.py::spawn`.
- D3. Admit once, use the resulting placement for every child as structured placement metadata, and pass the child-specific card and rendered prompt. Validate all children before launching. `rust/pg-spawnd/src/spawn.rs::validate` currently rejects this implement field; the early native and checkout branches also require the same check.

## State and ownership

Allocate child run identities before submission and preserve ordered child receipts. Hold the parent placement through dispatch; each child acquires its normal run ownership. A partial start preserves started children and records unresolved/refused children; a repeated admitted request must not start another copy of a child. Dry run makes ordered previews without owner leases.

## Call paths

- E1. `rust/pg-spawnd/src/spawn.rs::spawn` and `rust/pg-spawnd/src/placement.rs::native_spawn`/`checkout_spawn` route implement requests with findings to one splitter after placement, before child execution.
- E2. `src/plangraph/spawner/seat_spawn.py::spawn` is the compatibility caller. Replace its split with the one-line forwarding call once that cleanup fits the owner valve or has specific approval.

## Reuse

- R1. Share a Rust grouping helper with the route-plan projection to avoid recomputing Python writer groups on the dispatch path. `rust/plangraph-cli/src/review_git.rs::writer_groups` groups commit authors and does not define fixer overlap. Use the existing owner admission and child run publication.

## Tests

- X1. E1, changed. cargo target pg-spawnd::spawn::tests::implement_findings_split_production_threshold_and_placement. Asserts B1's production grouping and placement checks.
- X2. E1, changed. cargo target pg-spawnd::spawn::tests::implement_findings_split_child_ownership. Asserts B2's retry and result checks.

## Non-goals

- N1. Review splitting, threshold defaults and unrelated Python settings stay outside the change. The Python freeze permits only deletions or a one-line Rust call; D-7358 allows at most ten changed Python lines per PR and only to unblock a merge.

## Open questions

- How should the Python cleanup that exceeds ten lines be scheduled? Options are land Rust coverage first and hold cleanup for explicit owner direction, or obtain an owner decision revising the allowance. Default is land the Rust slice and leave cleanup pending.
- Should the aggregate reuse an existing owner group receipt or use the legacy `writers` envelope as the public surface? Options are a compatible envelope backed by owner group state or a separately approved response change. Default is the compatible envelope.

## Acceptance

Run the card's `check_cmd`. Each focused Cargo filter must execute its named tests.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The live Rust spawn entry produces three child records with four findings each and identical admitted placement; malformed selected layers and invalid findings fail before launch. | X1 |
| B2 | E1 | A one-group request has one rendered run, partial start exposes the exact child receipts, and retry does not duplicate a started child. | X2 |
| I3 | E2 | After the Rust test is green, the legacy production-threshold test is deleted with Test-Removal trailers naming its Rust replacement; the compatibility service forwards to Rust. | judged: Python freeze / cleanup has explicit authorization and respects the applicable line allowance / diff, Test-Removal trailers and Rust regression |
