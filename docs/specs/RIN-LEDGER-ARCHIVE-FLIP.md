# RIN-LEDGER-ARCHIVE-FLIP

- plan_source. Supplied item `plangraph:RIN-LEDGER-ARCHIVE-FLIP`, owner words D-7358 and D-7360 (2026-12-21), relayed in the spec brief.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`.
- card SHA-256. `21191389ed2283ca476aeb1d41e260c4ef6b002f702939915ddb5108ecae0206`.
- tree SHA-256. `b41cb9bf35ce17c4139b06e7947b54ef2d8e0834d5d83bc7d6c33a058b112971`.
- evidence_after_deploy. Retain private parity and archive readbacks, including a keeper-native close with the archive unavailable, and publish only counts, state transitions and synthetic acceptance receipts.

## Objective

Replace the Closes import with verified keeper-native decision closes before archiving the private data repository read-only.

## Decision sources

- The supplied brief makes a replacement for Closes import a prerequisite to archival. RIN-LEDGER-VIEWS, supplied as done, exports DECISIONS.md from keeper items. Keep that as a generated view and use keeper decision identity and typed closure scope as authority. Current md-sync derives closure work from decision rows and known keeper items. Some keeper verbs read or verify the same file directly (`tools/md_sync_dclose.py::collect`, `tools/md_sync_dclose.py::plan`, `src/plangraph/keeper/store_close.py::_decision_evidence`, `src/plangraph/keeper/store_decision_close.py::_fetch_row`, `src/plangraph/keeper/store_answer.py::_check_answer_decision`).
- Retain whole-key identity, project access, role/epoch, accepted decision status, exact commit when named, evidence floor and release/seat gates where applicable. Distinguish decision-only close, decision with commit evidence, and release/merged flows. Maintain idempotent results for an already applied decision and refusal for conflicting evidence. Preserve original decision ID and source revision for imported history (`docs/KEEPER.md:339`, `docs/KEEPER.md:355`, `docs/keeper/keeper-decision-close.md:24`, `docs/keeper-operations.md:83`).
- **Q1. What triggers a structured close?** Options are a keeper-routed explicit apply using the decision revision and target tuple, or automatic apply on decision acceptance with equivalent authorization and replay protection. Default to explicit apply with preview and audit.
- **Q2. How long does read-only parity run before archival?** Options are one complete dry-run reconciliation and explicit owner sign-off, or a longer agreed observation window. Default to a complete reconciliation with owner sign-off, including active close backlog and a rollback rehearsal.
- **Q3. What should happen when a remaining consumer requires a live Markdown checkout?** Options are to migrate it to the same keeper resolution path before archival or approve a private read-only generated compatibility view for a time-bounded reader. Default to migrate live authority consumers. A compatibility view cannot authorize writes or a close.

## State and ownership

After DATA-REPO-INTO-KEEPER imports and reconciles the canonical data, compare legacy preview and native preview on the same pinned decision revision. Preserve unmatched, conflicting and incomplete cases for owner disposition. The keeper owns the structured decision, target scope, transaction and audit event. Record close/answer and evidence in the existing transaction, rechecking active state and authority at apply. Stop legacy writers and the Closes importer only at cutover. Preserve the immutable final private repository revision and backup. After the replacement is authoritative and KEEPER-QUESTION-DEADLINE-SWEEP is live, archive the repository read-only with authorized owner action. A failed pre-archive check leaves read-only parity mode or the prior single-authority configuration. Recovery after archival restores keeper service from private state and never resumes dual writes (`src/plangraph/keeper/store_close.py::_close_on_decision`, `src/plangraph/keeper/store_decision_close.py::close_decision`, `docs/keeper-operations.md:16`).

## Call paths

- E1. Native keeper ledger cutover and decision authority. In `refresh_preview.rs`, keep the public native serve command and call the Rust launcher with `daemon::serve_with` and the ledger installer directly. Use the pre-run hook supplied by KEEPER-QUESTION-DEADLINE-SWEEP. The hook imports and binds keeper classes and module globals using the initialized interpreter before `keeper.daemon.run` is entered. It needs neither a live server object nor the release snapshot callback. Abort native startup on an installation error when structured authority is enabled. The optional release gate and `PG_LANDING_HOSTS` are independent. The startup capture and first HTTP request already use the installed policy. The standalone Python daemon retains legacy authority and is outside the archive cutover (`rust/plangraph-cli/src/keeper_policy/refresh_preview.rs:31`, `rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon.rs:67`, `rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon.rs:75`, `src/plangraph/keeper/daemon.py:136`, `src/plangraph/keeper/daemon.py:149`, `src/plangraph/keeper/daemon.py:164`, `rust/plangraph-cli/src/keeper_policy/refresh_preview/release.rs:155`).

Wrap the original source returned by `SupportMixin._adapter("decisions")` at the class boundary. Resolve against the current Store read or write view and reuse its adapter for nested operations, so direct callers and each newly built `Context` see the same contract. Preserve the original adapter methods, return shapes, error handling, pinned nested `snapshot()` semantics and revision freshness. Inventory all consumers before archive. Cover `has`, `text`, `_rows`, `_rows_strict`, `fields`, `decisions`, `waives`, `closes`, `closes_with_commits`, `has_closes_keyword`, `seat_waiver_cutoff`, and the `_document`, `_path` and `_from_origin` compatibility behavior used by the decision-book helpers. In legacy/parity mode delegate through the original source. In structured mode populate the interface from a pinned ledger view and disallow legacy authority fallback. Preserve the `decision_book` strict-read contract and use its existing uncached branch for a structured adapter without a file identity. Provide compatibility rows and fields from authorized imported data for remaining consumers. Structured close authorization uses typed scope. Attached decision evidence uses the same source via `DecisionVerifier.verify` and fails closed on unavailability (`src/plangraph/keeper/store_support.py:118`, `src/plangraph/keeper/store_support.py:134`, `src/plangraph/keeper/store_support.py:593`, `src/plangraph/keeper/evidence.py:604`, `src/plangraph/keeper/evidence_decisions.py:322`, `src/plangraph/keeper/evidence_decisions.py:528`, `src/plangraph/keeper/store_context.py:643`, `src/plangraph/keeper/store_context.py:739`, `src/plangraph/keeper/store_close.py:466`, `src/plangraph/keeper/store_runs.py:376`, `src/plangraph/keeper/store_runs.py:548`, `src/plangraph/keeper/store_runs.py:631`, `src/plangraph/keeper/store_waiver.py:184`).

Bind the separate Rust-backed `_row` and `_proof` functions on the `plangraph.keeper.store_decision_close` module at the same pre-run hook. They locate the immutable revision and verify exact accepted key and attached evidence in that revision. Retain original role, epoch, transactional rechecks, and event behavior. Python sources remain frozen (`src/plangraph/keeper/store_decision_close.py:25`, `src/plangraph/keeper/store_decision_close.py:68`, `src/plangraph/keeper/store_decision_close.py::close_decision`, `src/plangraph/keeper/store_answer.py::_check_answer_decision`).

Require adapter parity for the remaining archive consumers, including withdraw/reopen, verification, GO and waivers. Retire md-sync Closes import only when structured authority is active and the generated view cannot grant a close (`src/plangraph/keeper/store_withdraw.py`, `src/plangraph/keeper/api_routes.py::_close_on_decision`).


## Reuse

Reuse keeper close evidence, locks, role and route checks, existing close/answer events and the completed export. Use md-sync preview as a comparison oracle for legacy behavior. If the Q3 inventory exposes any additional authority caller, while answering Q3 name its file and implementation owner before making the card ready or archiving.

The implementation batch updates `docs/keeper-operations.md` once, under this card, for the stored seat verifier, the live roster evidence bindings, snapshot startup, ledger cutover and deadline publication. The code write sets remain disjoint. Include that doc and the generated mappings with the affected code in the same docs-map check range. Other mapped docs remain with the relevant implementation card.

Generate only the `docs-map.d/<fragment>.map` files identified by the table. Each listed source is an exact source pattern. The repository computes the filename from the pattern in `fragment_path`; no inventory exemption is needed for these new files (`rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`, `rust/worker-core/src/writer_docs_coverage.rs::read_inventory`).

| Exact source pattern | Destination |
| --- | --- |
| `rust/pg-spawnd/tests/stored_review_witness.rs` | `docs/keeper-operations.md` |
| `rust/worker-core/src/review_diff.rs` | `docs/keeper-operations.md` |
| `rust/plangraph-cli/src/keeper_policy/land_seat.rs` | `docs/keeper-operations.md` |
| `rust/plangraph-cli/tests/land_seat_diff.rs` | `docs/keeper-operations.md` |
| `rust/pg-spawnd/src/review_route/quota.rs` | `docs/spawner-leg-state.md` |
| `rust/plangraph-cli/src/runner/admission.rs` | `docs/ci-gate.md` |
| `rust/plangraph-cli/tests/ci_runner_balance.rs` | `docs/ci-watch.md` |
| `rust/plangraph-cli/src/keeper_data.rs` | `docs/KEEPER.md` |
| `rust/plangraph-cli/src/keeper_data/import.rs` | `docs/KEEPER.md` |
| `rust/plangraph-cli/src/keeper_data/project.rs` | `docs/KEEPER.md` |
| `rust/plangraph-cli/tests/keeper_data_migration.rs` | `docs/KEEPER.md` |
| `rust/plangraph-cli/tests/keeper_ledger_archive.rs` | `docs/keeper-operations.md` |
| `rust/plangraph-cli/tests/keeper_question_deadline.rs` | `docs/keeper-operations.md` |

## Tests

- X1. E1, changed. cargo target keeper_ledger_archive::structured_closes_replace_md_sync. Asserts B1's expected result. Fixture `rust/plangraph-cli/tests/keeper_ledger_archive.rs` (new). Drives existing close and answer entry points with an unavailable private checkout. Start native keeper with `PG_LANDING_HOSTS` unset and the archived checkout unavailable. Exercise the direct module-global path, the batch decision close with attached-evidence revalidation and the decision-backed owner answer. Cover decision-only, commit-scoped, visible/ineligible targets, old epochs, unauthorized actors and repeat apply.
- X2. E1, changed. cargo target keeper_ledger_archive::ledger_adapter_preserves_consumer_contract_at_startup. Asserts B1's expected result. Fixture `rust/plangraph-cli/tests/keeper_ledger_archive.rs` (new). Blocks the post-listen ready callback and exercises a startup snapshot and first authenticated decision request with the archive unavailable. Check repeated contexts, nested snapshots, strict error propagation, direct adapter consumers, GO, waiver and decision-book lookups with no archive fallback.
- X3. E1, changed. cargo target keeper_ledger_archive::archive_gate_refuses_incomplete_close_parity. Asserts B1's expected result. Fixture `rust/plangraph-cli/tests/keeper_ledger_archive.rs` (new). Drives pre-cutover verification with irreconcilable rows, an unmatched key, unretired consumers, view-only text and failed recovery rehearsal. Base md-sync cannot supply this archive-independent proof.
- X4. E1, changed. cargo target keeper_ledger_archive::archive_gate_accepts_complete_native_readback. Asserts B1's expected result. Fixture `rust/plangraph-cli/tests/keeper_ledger_archive.rs` (new). Drives the same gate with matching previews, explicit owner approval, record readbacks and a completed deadline sweep rollout.


## Non-goals

Public movement of the private data, automatic archive before acceptance, weakening close gates, and replacing the completed Markdown exporter.

## Acceptance

| ID | Entry point | Observable result | Checks |
| --- | --- | --- | --- |
| B1 | E1 | First-request decision consumers preserve their interface, and archival requires native authority and parity. | X1 X2 X3 X4 |

Run the card check. Require the completed data import and deadline prerequisites, a close on a fresh owner decision with the archived source unavailable, identical eligible-target parity and explained divergences, then read back the single-writer and read-only archive state.
