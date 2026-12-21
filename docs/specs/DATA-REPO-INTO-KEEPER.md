# DATA-REPO-INTO-KEEPER

- plan_source. Supplied item `plangraph:DATA-REPO-INTO-KEEPER`, owner words D-7358 and D-7360 (2026-12-21), relayed in the spec brief.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`.
- card SHA-256. `0caa991e1e226983e4a1754f1dd7ed7c959d983d1d73ac662314af686cdaa74c`.
- tree SHA-256. `a7d168568d133aa9b45e976c8f9ea09f47de6c23916bb8eb674b2f720d59eab5`.
- evidence_after_deploy. Keep private migration inventory and readback receipts under keeper access. Publish only redacted counts and test status. Record matching counts and stable IDs for decisions, questions, plans and graph edges.

## Objective

Move private decisions, owner questions and plans into the keeper database and render them on the authenticated keeper page.

## Decision sources

- D-7358 and D-7360 require the keeper database to own decisions, owner questions and plans, with the keeper page as their shared view. The two private decision sources named by the brief are `router/docs/decisions-log.md` and `router/DECISIONS.md`. Inventory them on the authorized host. The brief supplies the completed RIN-LEDGER-VIEWS direction, where DECISIONS.md is generated from keeper items. Reuse that representation and projection. The checkout has keeper item and decision structures and page consumption of questions and decisions. It still assembles some decision text through a configured adapter (`src/plangraph/keeper/schema_pg_baseline.py:13`, `src/plangraph/keeper/schema_pg.py:78`, `src/plangraph/keeper/store_read.py::_decision_text`, `src/plangraph/web/page_model.js:246`).
- Persist original decision IDs and provenance, project, accepted/superseded relationships and structured item references. Owner questions use keeper `kind=question` operator items. The option IDs, labels and default option ID are already in `items.choices`; `questions.key` already references the owner item key. Store canonical option IDs in the item's choices, and copy the selected default ID into the linked question's existing `default_answer` text field when opening it. Its timestamp `deadline`, `risk_tags`, state and linked `answers` are operational fields. There is no options column on `questions` and no new data store is needed (`src/plangraph/keeper/item_fields.py::check_choices`, `src/plangraph/keeper/schema_pg_baseline.py:26`, `src/plangraph/keeper/schema_pg.py:88`, `docs/KEEPER.md:863`). Plans use the existing item/parent/dependency graph and existing cards with original keys. Owner authentication and project visibility apply to all three groups. Import-time parsing can extract legacy facts, while post-cutover authority comes from structured rows.
- **Q1. Which source prevails for conflicting rows with one decision ID?** Options are to stop and reconcile individually through owner review, or trust one approved source for a documented subset. Default to reconciliation, with deterministic deduplication only for equivalent rows.
- **Q2. What should happen to unresolved legacy questions missing options, a default, or a deadline?** Options are private owner reconciliation before cutover or import an incomplete historical record outside the actionable queue. Default to owner reconciliation for open questions and preserve answered history. Restricted questions retain existing prohibitions on automatic defaults. Import at most one unresolved operational row for an owner item. Hold ambiguous multiple rows for reconciliation. The stored `questions.deadline` is the exact UTC instant; when only a legacy date is available, require owner confirmation of the intended instant before allowing automatic resolution.
- **Q3. What is the migration freeze scope?** Options are per-project freeze and cutover or a single coordinated freeze after parity. Default to one coordinated freeze while authority still spans shared decisions, with a read-only preview first.

## State and ownership

Keeper owns stable identities and write transactions. Use one pinned source revision and a private manifest with source identity, expected rows, validation, per-entry mappings, conflicts and completion receipt. Preview does no mutations. Repeat apply against the same source to reconcile by stable key and provenance. A conflict leaves the existing keeper object intact and prevents promotion. After freeze, check for drift since preview. A failed or partial import can resume after identifying the last committed unit. Switch active writers only after full readback and restored-backup rehearsal. Preserve private visibility in snapshots, generated files, diagnostics, artifacts and logs. Include synthetic fixtures only in this public repository (`src/plangraph/keeper/store_read.py::ReadMixin._snapshot`, `src/plangraph/inbox/routes.py::_list`, `tools/md_sync_plan.py::build_plan`).

## Call paths

- E1. Keeper data import and native or legacy snapshot entry points.

Provide an authorized private preview/apply for decision, question and plan import. Use ordinary keeper writes for plan items and the structured owner-question link. In the Rust `Python::daemon_ready` callback constructor, bind a keyword-aware Rust wrapper to `ReadMixin.snapshot` synchronously, before returning the callback to `daemon::serve`. The constructor runs before calling `plangraph.keeper.daemon.run`. The binding is therefore present before the startup signed snapshot and the first accepted HTTP request. The callback that Python later invokes with `ready(server)` performs no snapshot installation. The wrapper receives the store, the authenticated principal and raw filters. Run the existing `_run(principal, "snapshot", ...)` authorization and audit wrapper with a Rust callback that receives the keeper clock. Use the same class binding for committed read stores and signed snapshot capture, with row access limited to the existing principal or approved private publication scope. Expose the same pure Rust projection as `plangraph keeper data snapshot-project` for authorized fixture/readback use. Take no authorization claims from JSON input on the live path (`src/plangraph/keeper/store_read.py:242`, `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/daemon.rs::daemon_ready`, `rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon.rs:71`, `src/plangraph/keeper/daemon.py:136`, `src/plangraph/keeper/daemon.py:149`, `src/plangraph/keeper/daemon.py:164`, `src/plangraph/keeper/snapshot_io.py::_capture`).

The Rust bridge parses the extended block selectors before calling the legacy snapshot builder for existing fields and blocks. Reuse the same committed read view and item selection. Add explicit `questions` and `decisions` in Rust for full snapshots and honor explicit block selection. Do not return either group for an omitted explicit block. Filter question rows by the visible owner item and decision rows by authorized project/audience even without an item evidence citation. If access cannot be derived, exclude the row or refuse the scoped read. Never place private blocks in a wider publication target. Keep generation, event head, views, filtering and errors compatible for legacy callers (`src/plangraph/keeper/snapshot_filter.py:21`, `src/plangraph/keeper/snapshot_filter.py::build`, `src/plangraph/keeper/snapshot_filter.py::_full`, `src/plangraph/keeper/api.py:694`).

Render one owner queue from the authoritative join. Answered/timed-out status comes from the operational row. Include a plain-text rendering of structured choices and deadline in the existing visible question text field. The browser editor saves local drafts; only keeper answers alter the authoritative queue. RIN-LEDGER-ARCHIVE-FLIP owns decision-close cutover. KEEPER-QUESTION-DEADLINE-SWEEP owns deadline execution (`src/plangraph/web/page_model.js:246`, `src/plangraph/web/page_qa.js:4`, `src/plangraph/web/page_qa.js:175`).

The standalone Python daemon and direct `Store.snapshot()` calls in an interpreter without the Rust readiness hook retain the existing legacy snapshot contract, including the legacy block set. They require no native method. Keep those callers usable for compatibility and fixtures. Require native startup and a successful private readback before this migration becomes authoritative. Standalone snapshots cannot be promoted to the authoritative migrated view. Python source remains frozen (`src/plangraph/keeper/daemon.py:111`, `src/plangraph/keeper/daemon.py:244`, `src/plangraph/keeper/daemon.py:249`, `src/plangraph/keeper/store_read.py:242`).


## Reuse

Reuse the completed RIN-LEDGER-VIEWS exporter from the brief, keeper item and card writes, keeper answer state and existing web snapshot consumers. Use the legacy importer rules to map fields at the pinned revision. Keep its Markdown files as inputs for this migration only.

RIN-LEDGER-ARCHIVE-FLIP owns the generated docs-map fragments for this batch and the shared edits to `docs/keeper-operations.md`. Include the mapped documentation and the implementation changes it covers in the same checked landing range. See the scope table in the archive spec.

## Tests

- X1. E1, changed. cargo target keeper_data_migration::keeper_data_import_is_repeatable_and_projects_real_state. Asserts B1's expected result. Fixture `rust/plangraph-cli/tests/keeper_data_migration.rs` (new). Drives preview/apply and the authenticated snapshot/page on synthetic decisions, one owner queue and a plan graph. Assert decisions with no prior evidence citation still appear, question options/default/deadline survive, order and edges are stable, and repeat apply adds no duplicate.
- X2. E1, changed. cargo target keeper_data_migration::snapshot_binding_is_native_only. Asserts B1's expected result. Fixture `rust/plangraph-cli/tests/keeper_data_migration.rs` (new). Drives `Store.snapshot()` in a standalone interpreter, the standalone daemon, and the native keeper daemon. Assert the first two preserve the legacy block contract. For native startup, hold the post-listen callback and check the first startup snapshot and first authenticated reply already expose the authorized blocks, with no intervening mutation or callback. The base has no native projection.
- X3. E1, changed. cargo target keeper_data_migration::conflicting_or_advanced_source_blocks_cutover. Asserts B1's expected result. Fixture `rust/plangraph-cli/tests/keeper_data_migration.rs` (new). Exercises conflict, changed revision, interrupted apply and resumption. Preview and refusals leave the database unchanged by the refused operation.
- X4. E1, changed. cargo target keeper_data_migration::keeper_page_filters_private_decision_question_and_plan_fields. Asserts B1's expected result. Fixture `rust/plangraph-cli/tests/keeper_data_migration.rs` (new). Drives the same snapshot with authorized and unauthorized principals. Check unfiltered and explicit block responses, old block selection, exports and safe diagnostics as well as visible rows. Request each new block with reduced scope, request an unrelated block, and verify private rows never appear in either result.


## Non-goals

Archiving before functional parity, enabling a deadline timer, and publishing any private inputs or live migration manifests.

## Acceptance

| ID | Entry point | Observable result | Checks |
| --- | --- | --- | --- |
| B1 | E1 | Native startup and authored page view show only the authorized migrated data. Legacy reads retain their contract. | X1 X2 X3 X4 |

Run the card check. On the authorized host, read back the pinned import with no unresolved active conflicts. Show authenticated and reduced-scope page views, query the database for stable IDs and dependencies, and prove ordinary new keeper writes appear without a Markdown sync.
