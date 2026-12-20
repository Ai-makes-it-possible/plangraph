# DATA-RULES-DECISIONS-LESSONS-IN-OMNIGRAPH

plan_source: supplied keeper digest, router rule 9.19, D-7229, and data-repository main at fd59ea8b8d8d4f272199c7eb8f1d57da8b69ae72
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: bf33e1407f90fae982fd47d90deb279258df424e4dac94f985c85fa70aed099a
tree SHA-256: 898695053ca87432e22524881a0290eb89ed718a7f94add391d8f203bfb72851
evidence_after_deploy: Attach the verified graph manifest, exact reader revision and path disposition with the legacy checkout disconnected.

## Objective

Move routine readers of rules, decisions and lessons off the data checkout with a complete, read-back-verified Omnigraph projection.

## Decision sources

Apply router rule 9.19 (D-4702, D-5080, D-5200) and the later accepted D-7229 ruling. The keeper is authoritative for plans, specs and decisions. Omnigraph serves rules, decisions and lessons for routine readers after migration as a searchable projection with provenance and supersession. A decision proof that authorizes a write must bind the authoritative keeper decision and revision. The digest's archive condition requires complete path disposition. `rust/og-memory/src/lib.rs::validate` and `approved_schema.rs` define the existing writer and schema boundary. The base validated kinds do not include Lesson, so add and approve its typed representation through the same schema mechanism before publishing Lesson rows.

## State and ownership

The operator pins the actual migration source and input inventory. At the data-repository revision in `plan_source`, the tracked inputs are `router/DECISIONS.md`, `router/docs/decisions-log.md`, `router/docs/LESSONS.md`, and the full October 2026 lessons archive under `archive/`. The TSV index named in the digest lacks a tracked entry at that revision. Reconstruct a candidate index only by the verified existing index inputs and verify D-id and source coverage against the ledger, or block cutover if the actual index cannot be reconciled. Historical lessons and numeric rule sections remain distinguishable. The inventory records canonical key, kind, original revision and row location, supersession, normalized content hash and state. Conflicting normalized keys or ambiguous active revisions stop preflight.

Authorize publication through `og-memory` only. Use stable IDs per canonical rule, D-id and lesson key, with deterministic synthetic keys for archived lessons that never had one. Import history and typed supersession, preserve exact references and assign active status from the source, never ingestion order. Record progress by verified read-back receipt at its graph commit. The importer can resume following any partial failure using the same envelopes. An unknown or unverified result stays pending until reconciled by the existing writer. A manifest becomes eligible for reader cutover only after every required key and link reads back at a common verified revision with the expected counts and hashes.

## Call paths

Add offline plan and verified apply commands to `og-memory`, plus typed fetch of exact rule and D-id, search for lessons, and a versioned bundle for context indexing. Ordinary reads use the verified projection. Decision authority uses the current keeper revision and row identity.

Port the legacy document transport at `src/plangraph/keeper/evidence_decisions.py::read_decisions_origin`. `plangraph decision-document` reads the verified projection and emits the legacy UTF-8 document view with identical decision cells, row order, header and rule markers. Include decisions only when the projection agrees with the authoritative keeper revision. The command refuses mismatched, stale, ambiguous or missing authority and emits no partial document. Use a bounded request and preserve the adapter's `OSError` failure boundary and per-thread snapshot semantics. Delete the Git discovery/fetch/blob reads at this boundary. Keep the compatibility call to Rust on one Python line. `_read_document` still selects the production reader for `from_origin=True` and the explicit file reader for local fixtures. The compatibility view is generated on demand and requires no replica checkout or second index.

Preserve the methods and helpers that consume this shared document. The base callers and their required contracts are:

| Caller | Contract that must continue to work |
| --- | --- |
| `src/plangraph/keeper/context_sources.py::decision_texts`, `store_context.py` | Cached and fresh `decision_book`, canonical IDs, decision text, exact-token naming and supersession. |
| `src/plangraph/keeper/evidence.py::DecisionVerifier`, `store_oversight.py::grants` | `has` and scoped decision authority for evidence and grants. |
| `src/plangraph/keeper/store_runs.py`, `store_waiver.py`, `store_close.py` | `text`, `fields`, `seat_waiver_cutoff`, strict rows, whole-token `Waives` and `Closes`, and exact GO and commit scope. |
| `src/plangraph/spawner/base_fresh.py` | `_rows_strict`, `_canonical` and `_decision_cell` for exact GO checks. |
| `src/plangraph/keeper/config.py`, `tools/bench_keeper_snapshot.py`, `tools/md_sync.py`, `tools/md_sync_plan.py`, `tools/md_sync_dclose.py` | Constructor, timeout constant and local snapshot parser for config, benchmarks and archive replay. Production cutover must show no scheduled decisions-log replay remains active and no operation still depends on that replay. |

Review r1 muse: rejected, widening the Python caller edit set or adding per-method Rust calls would duplicate the transport boundary. At the base, `DecisionsAdapter._document` caches the result of `_read_document` and `read_decisions_origin` is its single production document read. Replacing that read preserves each method and helper above. The Rust entry point and its compatibility tests are in the write set.

Use the same versioned bundle in `rust/pg-ctx/src/nav/build.rs::build` and preserve section/D-id navigation and line locators from `nav/markdown.rs`. Existing explicit rules-file mode stays available for offline fixture builds. Replace decisions checkout preparation in `rust/plangraph-cli/src/keeper_policy/refresh_preview/repos.rs::Repositories::project` with verified projection setup. Switch the D-id branch of `rust/plangraph-cli/src/omniroute_go.rs::Kind::lookup` when it resolves routing-ledger decisions. Keep the question and run proof branches on their existing sources. Switch router skills and the current-truth order in `AGENTS.md` and document graph outage behavior. Keep the repo's independent checked-in lesson catalog and `plangraph lessons seen` keeper write scoped to their existing project functions. Where data lesson search is used, replace the external file reader with the shared typed query. Maintain an inventory of every reader, old source and replacement command, including scheduled readers. Verify owner claims before deleting or switching generated adapters.

Enumerate all tracked paths at the pinned data revision and record keeper, Omnigraph, plangraph code, or delete, with owner and verified locator. Include executable migration work owned by the installer and other data cleanup items. The archive gate uses the inventory with zero unassigned and zero unverified active paths. Keep the data checkout read-only during verification, and defer archival to its own item.

## Reuse

Use `rust/og-memory/src/commands.rs::run`, `lib.rs::validate`, the existing import and read-back modules, read-only query transport, normalized memory envelopes and supersession machinery. Use the scope distinctions in `docs/og-memory-contract.md`. Reuse `rust/pg-ctx/src/nav/build.rs` and the keeper evidence entry in `src/plangraph/keeper/evidence.py::DecisionVerifier` at the decision verifier. Avoid direct graph writes or parallel index stores.

## Tests

Rust import fixtures exercise duplicate/reordered runs, a colliding D-id, stable history/supersession, a missing expected index, partial publication, and retry/read-back. Assert offline preflight performs no write and fails incomplete parity. `decision_projection::legacy_document_serves_the_existing_adapter_without_a_data_checkout` drives `plangraph decision-document` against a synthetic projection, then exercises the existing adapter methods through the document boundary. Include nested snapshot reads, exact GO and scope lookup, missing or conflicting provenance, and a bounded failure that the adapter treats as an unreadable source. Read `tests/test_keeper_decisions_origin.py` and carry the affected origin and snapshot cases into the Rust integration target before removing superseded Git-transport cases. The context fixture resolves a rule and D-id while the data checkout is absent, and lesson search yields expected results at a pinned revision. The archive checker fixture rejects a single unassigned path, an active path with absent readback and a still-live data-dependent reader.

## Non-goals

Changing a ruling, making a projection the authority over a keeper decision, or archiving the data repository in this item.

## Acceptance

Run the Rust importer, context and resolver suites. Attach the pinned manifest, verified graph revision and receipts, reader cutover evidence with the data checkout disconnected, and complete archive disposition. Hold cutover on missing provenance or incomplete revalidation. Keep authority checks against the keeper throughout.

## Open point for the implementer

Verify the exact single-line compatibility call against `rust/pg-policy/src/line_policy/port_invocation.rs::validate` before cutover. The existing allowlist of invocation forms has no direct UTF-8 stdout return with a caller-supplied timeout. If the protected base still lacks that narrow form, obtain a scoped gate-edit ruling for the one decision-document bridge and its Rust parity tests before changing the gate in its owning lane. Keep this item on the existing source until the bridge passes the protected policy.
