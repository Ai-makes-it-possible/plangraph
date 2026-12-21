# SPAWND-IMPLEMENT-FINDINGS-SPLIT

- plan_source. sb1 item contract from the attended batch order, D-7334, D-7335, D-7207 and owner valve D-7358. SHA-256 df5fca7cac4034829f54df58226dad8085a598b5c892558616587304ea52d683
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. d58fcd41f7a9bffd382a12e924e79a8c84e34fb473fbaa5833e336081cc49fee
- tree SHA-256. f3fd4ad390a6d240319c20e1bb773df1473051e120ed4f837040c05ebbe8e810
- evidence_after_deploy. Retain the three-group Rust fixture receipt and the Python test replacement lineage when cleanup is authorized.

## Objective

Dispatch implement findings as Rust-managed fixer groups that each inherit the admitted placement.

## Decision sources

The source digest covers this UTF-8 contract locator, without a trailing newline.

> SPAWND-IMPLEMENT-FINDINGS-SPLIT — Dispatch implement findings as Rust-managed fixer groups that each inherit the admitted placement. D-7334, D-7335, D-7207 and owner valve D-7358

- D1. Resolve the trusted global threshold and tighten it with valid project/phase settings selected by the card. If the selected layer is malformed, retain the trusted threshold, matching `src/plangraph/settings.py::fixer_threshold` at lines 282–298. Invalid findings refuse before child launch. Never accept a threshold supplied by the card.
- D2. Use `src/plangraph/routing_support/fixer.py::split_findings` as the grouping oracle: overlap components and deterministic balancing preserve related findings and input order on ties. The global 6 and phase 4 case with independent findings gives three groups of four. Preserve existing single-group rendering, role filtering and the writer result envelope of `src/plangraph/spawner/seat_spawn.py::spawn`.
- D3. Admit once, use the resulting placement for every child as structured placement metadata, and pass the child-specific card and rendered prompt. Validate all children before launching. `rust/pg-spawnd/src/spawn.rs::validate` currently rejects this implement field; the early native and checkout branches also require the same check.

## State and ownership

Allocate child run identities before submission and preserve ordered child receipts. Hold the parent placement through dispatch; each child acquires its normal run ownership. A partial start preserves started children and records unresolved/refused children; a repeated admitted request must not start another copy of a child. Dry run makes ordered previews without owner leases.

## Call paths

- E1. `rust/pg-spawnd/src/spawn.rs::spawn` and `rust/pg-spawnd/src/placement.rs::native_spawn`/`checkout_spawn` route implement requests with findings to one splitter after placement, before child execution.
- E2. The installed Rust spawn front at `rust/pg-spawnd/src/run_query_cli.rs::spawn` forwards implement findings to the same admitted Rust entry. Ordinary CLI compatibility stays unchanged in this slice. The legacy splitter and its test are sources of parity evidence for a later authorized retirement.

## Reuse

- R1. Use one Rust grouping helper for the native route-plan projection and dispatch. Treat `src/plangraph/planner/routing.py:805` and `src/plangraph/spawner/seat_spawn.py:687` as read-only oracles. The admitted Rust path never invokes their grouping branches. `rust/plangraph-cli/src/review_git.rs::writer_groups` groups commit authors.

## Documentation

Mapped documentation updates cover the affected behavior in `docs/SPAWNER.md`.

Create the listed one-rule fragments using the exact source path as the pattern. Map `rust/pg-spawnd/src/fixer_split.rs` to `docs/operations/spawner-writer-launch.md`.

Document findings-aware dispatch in the writer launch and run-query guidance, and link the native behavior from the existing spawn capability.

## Tests

- X1. E1, changed. cargo target pg-spawnd::spawn::tests::implement_findings_split_production_threshold_and_placement. Asserts B1's production grouping and placement checks.
- X2. E1, changed. cargo target pg-spawnd::spawn::tests::implement_findings_split_child_ownership. Asserts B2's retry and result checks.

- X3. E2, changed. cargo target pg-spawnd::spawn::tests::implement_findings_split_installed_front. Asserts B3's installed CLI forwarding and receipt.

## Non-goals

- N1. Keep all Python sources and tests read-only in this card. A separate approved retirement card owns the compatibility caller, planner projection and test deletion with Test-Removal lineage. SPAWNER-ORCHESTRATOR-PARITY may cut over only after its actual launch path reaches Rust for findings.

## Open questions

- How should the Python cleanup that exceeds ten lines be scheduled? Options are land Rust coverage first and hold cleanup for explicit owner direction, or obtain an owner decision revising the allowance. Default is land the Rust slice and leave cleanup pending.
- Should the aggregate reuse an existing owner group receipt or use the legacy `writers` envelope as the public surface? Options are a compatible envelope backed by owner group state or a separately approved response change. Default is the compatible envelope.

## Acceptance

Run the card's `check_cmd`. Each focused Cargo filter must execute its named tests.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Global 6 and phase 4 yield three children of four with identical admitted placement. A malformed selected layer uses the trusted threshold. Invalid findings refuse before launch. | X1 |
| B2 | E1 | A one-group request has one rendered run, partial start exposes the exact child receipts, and retry does not duplicate a started child. | X2 |
| B3 | E2 | Installed Rust spawn forwards findings to the same daemon path and returns its three child receipts without invoking the Python splitter. | X3 |
