# KEEPER-GO-READ-PATHS-PORTED-TO-RUST

- plan_source. Batch sb5, pipeline-plan-1100 order, 2026-12-21 at 10:33 UTC. Keeper item `plangraph:KEEPER-GO-READ-PATHS-PORTED-TO-RUST` in the supplied order.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. fcaae00d7b0a62f09b5f64e772d25190a92266a90cb236a374ae785f72bdca41
- tree SHA-256. f538aa234cc8fd03f509687606c038a523b03df22282f9e7d9a5cc3dfc9a7df9
- evidence_after_deploy. For a pinned merged fixture or an authorized read-only keeper probe, record the resolved authority revision and the Rust acceptance or refusal for ready and merged-close.

Implementation follows D-7207. The D-7358 valve allows at most ten changed Python lines per pull request and applies only to an approved merge blocker. Any remaining compatibility handoff needs the applicable authorization before implementation.

## Objective

Move keeper decision reads and merged GO scope enforcement for close, ready, claim and reconciliation into Rust.

## Decision sources

Preserve D-7215 caller compatibility while following the subsequent owner decision to remove the Python reader. `src/plangraph/keeper/evidence_decisions.py::{read_decisions_origin,parse_rows,DecisionsAdapter,decision_book}` separates explicit local fixtures from freshly fetched protected authority and identifies D-id rows and their decision cells. `src/plangraph/keeper/store_runs.py::_merged_go_scope` and `src/plangraph/keeper/store_waiver.py::_merged_go_proof` own current scope/head refusals.

## State and ownership

The Rust adapter owns fetched revision, row parsing and bounded caches, keyed by configured authority and immutable revision for protected reads. Preserve fresh enforcement operations, timeouts, isolation from worktree and caller Git config, redacted Git errors and the distinction between absent and unreadable authority. Duplicate or retired decisions and malformed scope cannot authorize a change. Pin an authority snapshot for a scan and preserve the existing fresh commit-time proof if a mutating path checks again.

## Call paths

Follow `src/plangraph/keeper/store_context.py` call sites of `decision_book` in the ready and claim guard, including `src/plangraph/keeper/store_verbs.py::_claim`, `store_close.py::_decisions_adapter` for close-related decisions, `store_waiver.py::_close_merged` for explicit close and `store_close.py::close_merged_auto` for reconciliation. Preserve read-only previews and their refusal mapping. Inventory dynamic method references and non-keeper imports before deleting the module. The existing Rust daemon binding in `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/daemon.rs::ready` covers the live entry point. All other supported entry points must use the same reader before deletion.

## Reuse

Use `rust/plangraph-cli/src/land/go_document.rs::GoRow` grammar and fixtures where compatible and share common tokens where equivalence is proven. Port the current `go_row_check` and `merged_decision_delivery` row decoding in `src/plangraph/keeper/store_runs.py` with the same Rust reader, including the decision-cell boundary. Preserve legacy leading-head and selected head-only cases, explicit GO-KEYS precedence, cross-repo binding and exact Plan-Item ancestry within a named part from `store_runs.py::_merged_go_part`. The existing Rust `keeper_policy/merge_scope.rs::Request` selects delivered keys and continues to serve that separate input.

## Tests

`protected_decision_read_pins_fetched_blob` uses a local remote and divergent worktree. `go_scope_matches_legacy_and_train_rows` uses the existing prefix fixture, duplicate and retired IDs, no-GO and quoted text, explicit exclusion and missing-part trailers. `ready_and_claim_fail_closed_on_unreadable_go_authority` drives both verbs. `merged_close_and_auto_reconcile_use_same_go_reader` compares explicit, preview and reconciliation verdicts for positive and missing evidence. Include waiver and decision-close read compatibility before deleting the adapter tests.

## Non-goals

Keep state transitions, authorization, review policy, waiver semantics and decision-writing separate from the reader port. Delete Python logic and retired tests only after Rust covers the normal entry points under D-7207.

## Acceptance

Run the card command and audit remaining references with `git grep` for the legacy adapter, row parsers and GO-scope entry points. Require Rust execution at all four doors and a documented disposition for every surviving importer before removing Python.

## Open questions

- How should legacy entry points that currently import the Python module adopt the native reader (including `tools/md_sync.py` and `src/plangraph/spawner/base_fresh.py`)? Default proposed: gate adapter deletion on a shared native module available to those callers. Option: move each owning command to Rust first. Reconcile the complete caller and test write sets before dispatch if the selected path edits files beyond this port scope.
- Which deletion boundary should remove mixed Python tests? Default proposed: delete only cases made redundant by Rust coverage and preserve other cases. Option: retire the full owning test module once all its behavior has a Rust equivalent.
