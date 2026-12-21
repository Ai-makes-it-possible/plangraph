# DATA-REPO-INTO-KEEPER

- plan_source. Supplied item `plangraph:DATA-REPO-INTO-KEEPER`, owner words D-7358 and D-7360 (2026-12-21), relayed in the spec brief.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`.
- card SHA-256. `8f1ea2335b7053c76cd6db7276a40150cb3d9c5cb637757ff2b4464c340dba3f`.
- tree SHA-256. `a8cb31fc1bbf7b2db24b1f3d82dd95545d4dd85c57483c1aaa7ee524dee0252c`.
- evidence_after_deploy. Keep private migration inventory and readback receipts under keeper access. Publish only redacted counts and test status. Record matching counts and stable IDs for decisions, questions, plans and graph edges.

## Objective

Move private decisions, owner questions and plans into the keeper database and render them on the authenticated keeper page.

## Decision sources

- D-7358 and D-7360 require the keeper database to own decisions, owner questions and plans, with the keeper page as their shared view. The two private decision sources named by the brief are `router/docs/decisions-log.md` and `router/DECISIONS.md`. Inventory them on the authorized host. The brief supplies the completed RIN-LEDGER-VIEWS direction, where DECISIONS.md is generated from keeper items. Reuse that representation and projection. The checkout has keeper item and decision structures and page consumption of questions and decisions. It still assembles some decision text through a configured adapter (`src/plangraph/keeper/schema_pg_baseline.py:13`, `src/plangraph/keeper/schema_pg.py:78`, `src/plangraph/keeper/store_read.py::_decision_text`, `src/plangraph/web/page_model.js:246`).
- Persist original decision IDs and provenance, project, accepted/superseded relationships and structured item references. Owner questions are keeper owner items with stable key, options, default and deadline, using the existing question/answer storage for operational state. Plans use the existing item/parent/dependency graph and existing cards with original keys. Owner authentication and project visibility apply to all three groups. Import-time parsing can extract legacy facts, while post-cutover authority comes from structured rows.
- **Q1. Which source prevails for conflicting rows with one decision ID?** Options are to stop and reconcile individually through owner review, or trust one approved source for a documented subset. Default to reconciliation, with deterministic deduplication only for equivalent rows.
- **Q2. What should happen to unresolved legacy questions missing options, a default, or a deadline?** Options are private owner reconciliation before cutover or import an incomplete historical record outside the actionable queue. Default to owner reconciliation for open questions and preserve answered history. Restricted questions retain existing prohibitions on automatic defaults.
- **Q3. What is the migration freeze scope?** Options are per-project freeze and cutover or a single coordinated freeze after parity. Default to one coordinated freeze while authority still spans shared decisions, with a read-only preview first.

## State and ownership

Keeper owns stable identities and write transactions. Use one pinned source revision and a private manifest with source identity, expected rows, validation, per-entry mappings, conflicts and completion receipt. Preview does no mutations. Repeat apply against the same source to reconcile by stable key and provenance. A conflict leaves the existing keeper object intact and prevents promotion. After freeze, check for drift since preview. A failed or partial import can resume after identifying the last committed unit. Switch active writers only after full readback and restored-backup rehearsal. Preserve private visibility in snapshots, generated files, diagnostics, artifacts and logs. Include synthetic fixtures only in this public repository (`src/plangraph/keeper/store_read.py::ReadMixin._snapshot`, `src/plangraph/inbox/routes.py::_list`, `tools/md_sync_plan.py::build_plan`).

## Call paths

Provide an authorized private preview/apply path for decision, question and plan imports and use ordinary keeper create/edit/answer API paths for new writes. Extend existing snapshot assembly to pass authoritative decision and owner question projections and the plan graph to the authenticated page. Render one owner queue, suppress duplicate aliases from legacy derivation, and show access-filtered decision history alongside plans. Preserve structured question fields and include a plain-text rendering of the options, default and deadline in the existing visible question text field. The current page editor saves local drafts, so exercise the keeper API for recorded answers and verify the authoritative page projection from a clean browser. RIN-LEDGER-ARCHIVE-FLIP owns the close replacement and archival switch. KEEPER-QUESTION-DEADLINE-SWEEP owns schedule and deadline semantics (`src/plangraph/web/page_model.js::deriveQuestions`, `src/plangraph/web/page_model.js:246`, `src/plangraph/web/page_needs.js::rows`, `src/plangraph/web/page_qa.js:4`, `src/plangraph/web/page_qa.js:175`, `src/plangraph/keeper/store_answer.py::AnswerMixin.answer`).

## Reuse

Reuse the completed RIN-LEDGER-VIEWS exporter from the brief, keeper item and card writes, keeper answer state and existing web snapshot consumers. Use the legacy importer rules to map fields at the pinned revision. Keep its Markdown files as inputs for this migration only.

## Tests

- `keeper_data_import_is_repeatable_and_projects_real_state` drives preview/apply and the authenticated snapshot/page on synthetic decisions, one owner queue and a plan graph. Assert decisions with no prior evidence citation still appear, question options/default/deadline survive, order and edges are stable, and repeat apply adds no duplicate.
- `conflicting_or_advanced_source_blocks_cutover` exercises conflict, changed revision, interrupted apply and resumption. Preview and refusals leave the database unchanged by the refused operation.
- `keeper_page_filters_private_decision_question_and_plan_fields` drives the same snapshot with authorized and unauthorized principals. Check raw responses, exports and safe diagnostics as well as visible rows.

## Non-goals

Archiving before functional parity, enabling a deadline timer, and publishing any private inputs or live migration manifests.

## Acceptance

Run the card check. On the authorized host, read back the pinned import with no unresolved active conflicts. Show authenticated and reduced-scope page views, query the database for stable IDs and dependencies, and prove ordinary new keeper writes appear without a Markdown sync.
