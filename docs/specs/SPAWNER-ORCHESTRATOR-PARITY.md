# SPAWNER-ORCHESTRATOR-PARITY

- plan_source. sb1 item contract from the attended batch order, D-6524, D-6528, rule 3.65 and one-door plan v9 step 6. SHA-256 f8c2cd5cfa5bac0779c33df13b7d81b75095100ad7cb50e6daca8166453f3788
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 9dee8591b280c99f093a5ef8af55e56500c805288ec22163dc21cf28e293622b
- tree SHA-256. 17a032782b8452e8458c869430d60135fcbaede3146f83e7d2afeb49d8096b58
- evidence_after_deploy. Capture one writer on each worker transport through the approved door, paired with the ACCEPT for its reviewed head, plus owner records and retirement proof for plan-order scripts.

## Objective

Move every plan-order writer, review and research run to the Rust daemon's admission and run records.

## Decision sources

The source digest covers this UTF-8 contract locator, without a trailing newline.

> SPAWNER-ORCHESTRATOR-PARITY — Move every plan-order writer, review and research run to the Rust daemon's admission and run records. D-6524, D-6528, rule 3.65 and one-door plan v9 step 6

- D1. Use registered writer GPT-6.2 Sol medium and review Claude Sonnet high as specified by D-6524/D-6528. Follow the resumed-review identity contract for the same scope and head lineage; prerequisite LE-REVIEW-ROUND-STARTS-NEW-REVIEWER-SESSION defines when a new session is required.
- D2. Parity inputs come from `src/plangraph/spawner/mcp.py` tool schema and dispatch: seats, model_or_combo, override_reason, review_scope, findings and research. `rust/pg-spawnd/src/spawn.rs::validate` rejects several of these today. Audit the effective override before planning, bind policy-valid review scope and forward findings unchanged through the new transport. The transport slice lands first. SPAWND-IMPLEMENT-FINDINGS-SPLIT owns the admitted splitter and its findings-specific integration check. Enable the findings production path only once that dependency passes.
- D3. Use one admitted placement and one owner record shape on both transports. Decision-only compatibility calls may remain. The Rust-owned paths covered here, including findings, never call a Python process launcher; prove the relevant native ports before replacing scripts or enabling the cutover. Remaining out-of-slice legacy entry points are retired through the one-door milestone.

## State and ownership

The daemon owns admission, placement, execution, leases and terminal publication. Preserve request IDs and owner pointers across SSH/WSL transport, never retry an ambiguous start without checking the owner. Use the existing steer queue and receipt for supported harnesses and a typed unsupported result for other harnesses. Refusals and dry runs acquire no execution lease.

## Call paths

- E1. `rust/plangraph-cli/src/plan_order_launch.rs::run` sends the installed Rust CLI request. This card owns the installed CLI transport in `rust/pg-spawnd/src/run_query_cli.rs` and the native/checkout forwarding in `rust/pg-spawnd/src/placement.rs`. Route all three variants through the same Rust admission reached by `rust/pg-spawnd/src/tools.rs::dispatch`. Pass the original explicit selector through to daemon admission. RL20 owns the override decision and its integration check, and does not modify these transport sources. Preserve the published tool manifest parity in `tests/test_spawnd_tools_fixture.py`; cover extra compatibility arguments with Rust dispatcher fixtures.
- E2. `rust/pg-spawnd/src/spawn.rs::spawn` and `rust/pg-spawnd/src/runs.rs::Runs::start_prepared` dispatch writer, review, seats and research. Remote legs use the existing host registry and `rust/pg-spawnd/src/run_owner_client.rs`.
- E3. `rust/pg-spawnd/src/native_steer.rs::mcp` and `local_cli` resolve steer to the owner. Resume review from the recorded session identity via the existing review lifecycle.

## Reuse

- R1. Reuse `rust/pg-spawnd/src/seat_fallback.rs`, `rust/pg-spawnd/src/native_steer.rs`, `rust/pg-spawnd/src/review_part_executor.rs`, existing placement and the driver CLI. Consult `skills/attended-implementer/references/placement.md` for worker placement.

Map `rust/pg-spawnd/tests/orchestrator_parity.rs` to `docs/operations/spawner-run-queries.md`.

Update the public spawner guide, the writer launch guide and run-query guidance for the Rust entry paths and receipts. Link the capability row to the corresponding command documentation.

Before dispatch, replace each docs-map placeholder in the card and tree with the canonical fragment path derived from the mapped source pattern by SHA-256. Recompute both spec digests after expansion. The placeholder identifies one fragment.

## Tests

- X1. E1, changed. cargo target plan_order_launch::parity_forwards_audited_run_inputs. Asserts B1's complete forwarded request and audit. Test files: `rust/plangraph-cli/tests/plan_order_launch.rs` (changed).
- X2. E2, changed. cargo target pg-spawnd::spawn::tests::orchestrator_parity_native_run_shapes. Asserts B2's run and refusal checks. Test files: `rust/pg-spawnd/src/spawn.rs` (changed).
- X3. E3, changed. cargo target pg-spawnd::spawn::tests::orchestrator_parity_steer_and_resume. Asserts B3's steer and session checks. Test files: `rust/pg-spawnd/src/spawn.rs` (changed).

- X4. E1, changed. cargo target orchestrator_parity::orchestrator_parity_installed_transport_reaches_owner. Asserts B1's installed normal, native and checkout transports and original selector forwarding, using the real binary and a fake owner. Test files: `rust/pg-spawnd/tests/orchestrator_parity.rs` (new).

## Non-goals

- N1. This slice leaves auth guarding, fleet counter and full Python code retirement to the named one-door steps. Apply D-7207 and D-7358 to any compatibility cleanup.

## Open questions

- Which public trigger proves step 6 after the December CLI-only order? Options are the CLI against daemon admission, or an owner-authorized isolated MCP parity replay alongside CLI production. Default is CLI for production and fixture coverage for the MCP wire shape.
- Where are the private plan-order launch scripts, and which precise file list is authorized for deletion? Options are attach a pinned owner inventory as a separate retirement card, or wait for the driver to identify the files. Default is a pinned separate card and keep step 6 open until its retirement proof is attached.

## Acceptance

Run the card's `check_cmd`. Each focused Cargo filter must execute its named tests.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A front forwards each legacy input through the native admission contract instead of dropping it; missing override justification refuses and valid reasons appear in the run audit. | X1 X4 |
| B2 | E2 | Fake worker transports produce equivalent owner records for writer, review/seats and research; rejected role/scope inputs never start. | X2 |
| B3 | E3 | Supported steer queues once on the owner, unsupported steer returns a typed refusal, and a review follow-up reuses its compatible session identity. | X3 |
| I4 | E1 | Both worker receipts bind the reviewed writer head to ACCEPT, and the plan-order writer/review scripts have been retired. | judged: live and external evidence / both transports pass and old launchers are removed in their owning checkout / owner run receipts and script inventory |
