# KEEPER-GO-READ-PATHS-PORTED-TO-RUST

- plan_source. Batch sb5, pipeline-plan-1100 order, 2026-12-21 at 10:33 UTC. Keeper item `plangraph:KEEPER-GO-READ-PATHS-PORTED-TO-RUST` in the supplied order.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. aa65d013b217d713a4d7b4d9a5bf24b76e0035b56f3503fcd472fd9b4e1a899b
- tree SHA-256. 2bb2ea7dc449ff37dcc411678cd638ff5143a3ed0ecdb21e261d125b7987b43b
- evidence_after_deploy. For a pinned merged fixture or an authorized read-only keeper probe, record the resolved authority revision and the Rust acceptance or refusal for ready and merged-close.

Implementation follows D-7207. Put new behavior in Rust and retire redundant Python by deletion after its supported callers switch.

## Objective

Move keeper decision reads and merged GO scope enforcement for close, ready, claim and reconciliation into Rust.

## Decision sources

Preserve D-7215 caller compatibility while following the subsequent owner decision to remove the Python reader. `src/plangraph/keeper/evidence_decisions.py::{read_decisions_origin,parse_rows,DecisionsAdapter,decision_book}` separates explicit local fixtures from freshly fetched protected authority and identifies D-id rows and their decision cells. `src/plangraph/keeper/store_runs.py::_merged_go_scope` and `src/plangraph/keeper/store_waiver.py::_merged_go_proof` own current scope/head refusals.

## State and ownership

The Rust adapter owns fetched revision, row parsing and bounded caches, keyed by configured authority and immutable revision for protected reads. Preserve fresh enforcement operations, timeouts, isolation from worktree and caller Git config, redacted Git errors and the distinction between absent and unreadable authority. Duplicate or retired decisions and malformed scope cannot authorize a change. Pin an authority snapshot for a scan and preserve the existing fresh commit-time proof if a mutating path checks again.

## Call paths

Before deleting parser definitions, settle all import paths with one shared Rust reader.

- The native package exports the existing `plangraph.keeper.evidence_decisions` module API with the same result and exception shapes. The adapter and book importers remain untouched under the default packaging plan: `src/plangraph/keeper/config.py:35`, `context_sources.py:28`, `evidence.py:19`, `store_context.py:42`, `src/plangraph/spawner/base_fresh.py:157`, `tools/md_sync.py:45`, `tools/md_sync_plan.py:23` and `tools/bench_keeper_snapshot.py:25`. Install the extension in the same managed package used by the daemon, local CLI, tools and tests. Import the module in a cold interpreter whose package contains no Python adapter.
- The runtime that consumes `store_runs.py` and `store_waiver.py` must expose the imported function names as native exports before dependent imports complete. Preserve `go_row_check` for `src/plangraph/keeper/cli_check.py:239` and `merged_decision_delivery` for `src/plangraph/keeper/store_context.py:44,451,486` until the native replacements for those call sites are active. Preserve `_go_statement`, `_go_binding`, `_go_leading_head` and `_names_item` for `store_context.py:796–797`, `tools/merge_batch_land.py:497` and the Rust/Python fixtures. Bind once during native startup, before the server's first snapshot or HTTP request (`src/plangraph/keeper/daemon.py:123–151`). Prove imports work both when the extension loads first and when these store modules trigger its load.
- Keep `store_close.py::_decisions_adapter` and its decision-close callers on the shared authority. Run `store_context.py` ready/claim guards, `store_verbs.py::_claim`, `store_waiver.py::_close_merged` and `store_close.py::close_merged_auto` through the native reader. Keep refusal mapping, preview, close-time revalidation and bounded Git reads.
- The card's read set inventories existing importers and tests. A caller with unchanged imports is verified against the shipped Rust export; its Python file stays frozen. The write set names deletion sites and Rust test adapters that must switch their loader or assert the native path. If a runtime cannot install or load the extension, migrate that launcher in Rust and complete its card before deleting its Python fallback.

## Reuse

Use `rust/plangraph-cli/src/land/go_document.rs::GoRow` grammar and fixtures where compatible and share common tokens where equivalence is proven. Port the current `go_row_check` and `merged_decision_delivery` row decoding in `src/plangraph/keeper/store_runs.py` with the same Rust reader, including the decision-cell boundary. Preserve legacy leading-head and selected head-only cases, explicit GO-KEYS precedence, cross-repo binding and exact Plan-Item ancestry within a named part from `store_runs.py::_merged_go_part`. The existing Rust `keeper_policy/merge_scope.rs::Request` selects delivered keys and continues to serve that separate input.

## Tests

`protected_decision_read_pins_fetched_blob` uses a local remote and divergent worktree. `go_scope_matches_legacy_and_train_rows` uses the prefix fixtures, duplicate and retired IDs, no-GO and quoted text, explicit exclusion and missing-part trailers. `ready_and_claim_fail_closed_on_unreadable_go_authority` drives both verbs. `merged_close_and_auto_reconcile_use_same_go_reader` compares explicit, preview and reconciliation verdicts. Cover waiver and decision-close compatibility.

`native_decision_imports_survive_python_deletion` cold-imports every production entry point above and exercises its call with the packaged artifact and the Python reader absent. Include both import orders, a missing-native-module failure and the local fixture route. `retired_go_exports_remain_callable` drives CLI GO-row checking, delivery lookup and the train helper through their existing names with native implementation. Migrate the direct Rust test adapters in the card. For Python tests retain mixed behavior suites unchanged and exercise them with the installed native compatibility layer, including `tests/test_keeper_close_merged_review_fixes.py:612` and `tests/test_keeper_close_merged_router_path.py:160,175`. Retire the three parser/origin-only Python tests listed in the tree only after the equivalent Rust coverage runs.

## Non-goals

Keep state transitions, authorization, review policy, waiver semantics and decision-writing separate from the reader port. Delete Python logic and retired tests only after Rust covers the normal entry points under D-7207.

## Acceptance

Run the card checks with an installed native module on every supported interpreter entry point and a disposable keeper. Compare the tree inventory with `git grep` for the legacy module, GO reader symbols and remaining dynamic call sites. Require proof for the daemon, direct CLI, tools and retained fixture imports before deleting any source. Run the mixed compatibility suites through the packaged native reader. Keep the deletion pending if any supported launcher still requires a Python definition. No new or edited Python line is required by the proposed cutover.

## Open questions

- Which native extension placement is authorized for the legacy interpreter entry points? The proposed default ships a shared import-compatible Rust module with the Keeper environment and binds the GO exports before dependent imports. Alternatively move each owning launcher to Rust before its reader's deletion. If that path is selected, make the launcher migration an explicit prerequisite and expand the card to its actual routes and files before dispatch.
- Which fixture setup is supported for the frozen mixed Python tests? The proposed default runs them with the installed native module and retains their source. Alternatively port an owning mixed suite to Rust in a separate prerequisite, then delete it only after equivalent coverage.
