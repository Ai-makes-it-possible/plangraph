# RIN-LEDGER-ARCHIVE-FLIP

- plan_source. Supplied item `plangraph:RIN-LEDGER-ARCHIVE-FLIP`, owner words D-7358 and D-7360 (2026-12-21), relayed in the spec brief.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`.
- card SHA-256. `230675637ecc820369317d1ad334d421d24e2aba2a345c40f1ab76ec5604bf1f`.
- tree SHA-256. `d155c4bf4da4ded54803c9d7ef60e9d2bb4884bca24d6a1e3dda249ea5e333d8`.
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

Install the Rust structured decision resolver at native keeper startup, using the existing service binding on the store and its read views. Bind the decision adapter used by `CloseMixin._decision_evidence` and `_closes_token_sha`, the `_row` and `_proof` functions called by `store_decision_close.close_decision`, and the answer-authority check used by `AnswerMixin._check_answer_decision`. Use the same accepted decision revision and exact scoped key/commit inputs at each entry. The replacement `_row` returns a token for the immutable keeper decision revision. The replacement `_proof` checks the exact accepted key in the typed record and binds the decision evidence receipt to that revision. Preserve transactional rechecks, epoch/claim constraints and the event transaction. Use typed accepted decision scope rather than translating it back to Markdown or granting authority through the exported view (`rust/plangraph-cli/src/keeper_policy/refresh_preview/release.rs::install_gate`, `src/plangraph/keeper/store_close.py::_decision_evidence`, `src/plangraph/keeper/store_close.py::_closes_token_sha`, `src/plangraph/keeper/store_decision_close.py::close_decision`, `src/plangraph/keeper/store_answer.py::_check_answer_decision`).

Keep Python source frozen at these entry points. Install the replacements in Rust so the archived path no longer invokes the displaced file-backed decision authorizers. The tree assigns all behavior budget to Rust. If an adapter seam needs a source edit, record it as a scope decision with the operator before implementation. D-7207 and D-7358 allow only deletions and a one-line Rust command call for an actual merge blocker, with at most ten changed Python lines total per PR, including deletions (`src/plangraph/keeper/store_close.py:504`).

Retire deployed md-sync Closes import at cutover. Inventory remaining Markdown authority consumers, including withdraw/reopen, verification of attached evidence and waivers. Require a resolved keeper path or approved private read-only compatibility for each before archiving. Exercise each close variant with the private checkout unavailable and verify the generated view cannot authorize a close (`src/plangraph/keeper/store_withdraw.py`, `src/plangraph/keeper/evidence_decisions.py::DecisionsAdapter`, `src/plangraph/keeper/api_routes.py::_close_on_decision`).


## Reuse

Reuse keeper close evidence, locks, role and route checks, existing close/answer events and the completed export. Use md-sync preview as a comparison oracle for legacy behavior. If the Q3 inventory exposes any additional authority caller, while answering Q3 name its file and implementation owner before making the card ready or archiving.

## Tests

- `structured_closes_replace_md_sync` drives existing close and answer entry points with an unavailable private checkout. Cover decision-only, commit-scoped, visible/ineligible targets, old epochs, unauthorized actors and repeat apply.
- `archive_gate_refuses_incomplete_close_parity` drives pre-cutover verification with irreconcilable rows, an unmatched key, unretired consumers, view-only text and failed recovery rehearsal. Base md-sync cannot supply this archive-independent proof.
- `archive_gate_accepts_complete_native_readback` drives the same gate with matching previews, explicit owner approval, record readbacks and a completed deadline sweep rollout.

## Non-goals

Public movement of the private data, automatic archive before acceptance, weakening close gates, and replacing the completed Markdown exporter.

## Acceptance

Run the card check. Require the completed data import and deadline prerequisites, a close on a fresh owner decision with the archived source unavailable, identical eligible-target parity and explained divergences, then read back the single-writer and read-only archive state.
