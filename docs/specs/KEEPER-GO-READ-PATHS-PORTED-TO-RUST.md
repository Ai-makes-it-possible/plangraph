# KEEPER-GO-READ-PATHS-PORTED-TO-RUST

- plan_source. Batch sb5, pipeline-plan-1100 order, 2026-12-21 at 10:33 UTC. Keeper item `plangraph:KEEPER-GO-READ-PATHS-PORTED-TO-RUST` in the supplied order.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 54ff6f5ab662ec942c3364a3a25776bf377598ac66c9afbe33cf4c165a49745a
- tree SHA-256. bb3baf55cea738cd0a83e2e0bd4ba09f446eae8d6289a5bcbcecdd4f311e866e
- evidence_after_deploy. For a pinned merged fixture or an authorized read-only keeper probe, record the resolved authority revision and the Rust acceptance or refusal for ready and merged-close.

Implementation follows D-7207. Put new behavior in Rust and retire redundant Python by deletion after its supported callers switch.

## Objective

Move keeper decision reads and merged GO scope enforcement for close, ready, claim and reconciliation into Rust.

## Decision sources

Preserve D-7215 caller compatibility while following the subsequent owner decision to remove the Python reader. `src/plangraph/keeper/evidence_decisions.py::{read_decisions_origin,parse_rows,DecisionsAdapter,decision_book}` separates explicit local fixtures from freshly fetched protected authority and identifies D-id rows and their decision cells. `src/plangraph/keeper/store_runs.py::_merged_go_scope` and `src/plangraph/keeper/store_waiver.py::_merged_go_proof` own current scope/head refusals.

## State and ownership

The Rust adapter owns fetched revision, row parsing and bounded caches, keyed by configured authority and immutable revision for protected reads. Preserve fresh enforcement operations, timeouts, isolation from worktree and caller Git config, redacted Git errors and the distinction between absent and unreadable authority. Duplicate or retired decisions and malformed scope cannot authorize a change. Pin an authority snapshot for a scan and preserve the existing fresh commit-time proof if a mutating path checks again.

## Call paths

Before deleting parser definitions, switch all import paths to one Rust implementation. The native package is import-compatible in an ordinary CPython process, including the standalone CLI and tools.

- Build a co-versioned native artifact set with entry points for `evidence_decisions`, `store_runs`, `store_waiver` and `store_context`. Put each extension beside the corresponding legacy source in the package directory actually resolved by the caller, including when a tool prepends the checkout's source directory (`tools/md_sync_plan.py`). Publish and verify the complete set for the selected interpreter ABI in one release. Missing, partial or wrong-ABI artifacts block the release and the source deletion. Keep the current package available for rollback.
- Each store extension is a native facade. Use multi-phase CPython initialization so the correctly qualified module is present in the module registry before its execution phase. Publish the module's native GO exports first. Execute just the pinned sibling source file's remaining body directly in that module namespace with the original package identity. Open the exact sibling file without importing the module by name again. Install the Rust mixin methods after the legacy classes are defined and before the loader returns. The Python changes in the tree are deletions of replaced definitions or superseded tests. The runtime needs neither a startup import hook nor a daemon-only callback.
- Preserve `store_runs.go_key_scope` before executing the waiver source. `src/plangraph/keeper/store_waiver.py:33` imports it at module load and lines 77, 193 and 517 call it. Preserve `go_row_check` for `src/plangraph/keeper/cli_check.py:239` and `merged_decision_delivery` for `src/plangraph/keeper/store_context.py:44,451,486`. Preserve `_go_binding`, `_go_statement`, `_go_leading_head` and `_names_item` for the context guard (`src/plangraph/keeper/store_context.py:796–797`), `tools/merge_batch_land.py:497` and standalone fixtures. Keep unrelated exports such as the three mixins and `_known_family` through the remaining module bodies (`src/plangraph/keeper/store.py:50,54` and `src/plangraph/keeper/store_review.py:43`).
- Export the original `plangraph.keeper.evidence_decisions` API with equivalent results and exceptions. Existing imports in config, context_sources, evidence, store_context, base_fresh, md_sync, md_sync_plan and the benchmark stay as inventoried in the read set. For the Python-facing adapter, resolve the live module attribute `read_decisions_origin` on each protected read rather than replacing the call with a cached Rust function pointer. Its default callable invokes the shared Rust reader. Keep the original budget, error and cache behavior at that boundary (`src/plangraph/keeper/evidence_decisions.py:371–380`). Calls from Rust-only consumers use the Rust reader directly.
- Keep the ready and claim guards in the existing request flow, including `src/plangraph/keeper/store_verbs.py::_claim`. Explicit merged close and reconciliation continue through `src/plangraph/keeper/store_waiver.py::_close_merged` and `src/plangraph/keeper/store_close.py::close_merged_auto`. Through the facades, these callers and direct Store fixtures use the same native GO checks. This replaces the daemon-only binding plan in sb5f. The operator-gate lift can use this adapter after the GO port lands.

## Reuse

Keep one parser. The landing parser's `GoRow` is only visible inside its own module hierarchy in `rust/plangraph-cli/src/land/go_document.rs`. Move only equivalent token decoding into the public Rust decision API, then have the existing landing parser call that API where the grammar matches. Preserve its landing-specific rules and leave protected job acceptance in the baseline command/CI item. Preserve the old keeper contracts for legacy leading-head and selected head-only cases, explicit GO-KEYS precedence, cross-repo binding, and exact Plan-Item ancestry within a named part (`src/plangraph/keeper/store_runs.py::_merged_go_part`). The Rust merge-scope selector continues to choose delivered keys through its existing path.

## Tests

`protected_decision_read_pins_fetched_blob` uses a local remote and divergent worktree. `go_scope_matches_legacy_and_train_rows` uses the prefix fixture, duplicate and retired IDs, no-GO and quoted text, explicit exclusion and missing-part trailers. `ready_and_claim_fail_closed_on_unreadable_go_authority` drives both verbs. `merged_close_and_auto_reconcile_use_same_go_reader` compares explicit, preview and reconciliation verdicts, including waiver and decision-close controls.

`native_decision_imports_survive_python_deletion` starts a fresh ordinary CPython process for each import order with the adapter source absent and the replaced definitions deleted from the three source modules. Start with each native facade independently, import the CLI, train helper and direct Store fixtures, and check that the compiled artifacts supplied the exports. `retired_go_exports_remain_callable` drives CLI GO-row checking, ready/claim delivery and the train helper, including the imported `go_key_scope`. `python_adapter_observes_origin_reader_replacement` patches and restores the module attribute in process and checks value, propagated failure and timeout. Run the unchanged mixed suites at `tests/test_keeper_lease_cfg.py:43`, `tests/test_spawner_base_fresh.py:635` and `tests/test_spawner_base_fresh_worktree.py:180`. `decision_bundle_is_complete_before_publication` checks that a missing, mixed-release or wrong-ABI member blocks publishing. Retire only the three legacy parser/origin test files listed in the tree after the matching Rust cases pass.

| ID | Rust test | File | Tree status |
| --- | --- | --- | --- |
| X1 | `protected_decision_read_pins_fetched_blob` | `rust/plangraph-cli/tests/keeper_go_reads.rs` | new |
| X2 | `go_scope_matches_legacy_and_train_rows` | `rust/plangraph-cli/tests/keeper_go_reads.rs` | new |
| X3 | `ready_and_claim_fail_closed_on_unreadable_go_authority` | `rust/plangraph-cli/tests/keeper_go_reads.rs` | new |
| X4 | `merged_close_and_auto_reconcile_use_same_go_reader` | `rust/plangraph-cli/tests/keeper_go_reads.rs` | new |
| X5 | `native_decision_imports_survive_python_deletion` | `rust/plangraph-cli/tests/keeper_go_reads.rs` | new |
| X6 | `retired_go_exports_remain_callable` | `rust/plangraph-cli/tests/keeper_go_reads.rs` | new |
| X7 | `python_adapter_observes_origin_reader_replacement` | `rust/plangraph-cli/tests/keeper_go_reads.rs` | new |
| X8 | `decision_bundle_is_complete_before_publication` | `rust/plangraph-cli/src/host_sync_release/tests.rs` | changed |

## Non-goals

Keep state transitions, authorization, review policy, waiver semantics and decision-writing separate from the reader port. Delete Python logic and retired tests only after Rust covers the normal entry points under D-7207.

For mapped documentation, replace the decision fetch and verifier paragraph in `docs/KEEPER.md:266–308` and put additional detail in `docs/keeper/keeper-decision-close.md`. Keep the shared keeper guide at or below its starting line count (994 at this base), including after combining these specs.

## Acceptance

Run the card checks with the installed native set and a disposable keeper. Repeat the cold import tests from both an installed package and a checkout using the existing source-directory override. Verify the loader, GO behavior and patchable adapter function before deleting any Python source. Compare the named inventory with `git grep` for legacy module and GO-scope users. Run the cited unchanged mixed suites against the packaged reader. Missing facade, unsupported ABI or unresolved legacy launcher keeps the source-deletion step pending.

Resolve each `docs-map.d/<...-fragment>.map` placeholder to the filename derived from its exact source path before implementation. The matching tree row supplies the source and destination (`CONTRIBUTING.md:517`).

## Open questions

- Which native package locations may the release publisher manage? The proposed default installs extensions in the actual managed Keeper package directory for each supported interpreter, including the deployment's source-directory override. If a launcher cannot use that layout, move that launcher to Rust first and name its release and test files before deleting its Python fallback.
- Which interpreters and standalone tool installations must ship in the first rollout? The proposed default requires parity on every currently supported entry point. Alternatively split runtime packaging into an approved prerequisite and keep the existing source while any supported installation is unchecked.
