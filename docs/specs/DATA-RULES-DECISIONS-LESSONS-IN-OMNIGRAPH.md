# DATA-RULES-DECISIONS-LESSONS-IN-OMNIGRAPH

plan_source: supplied keeper digest, router rule 9.19, and D-7229
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: 0a1b106f41122694563df1f92d9ec798a7b34911ff24f4658c90acf600c6d8d3
tree SHA-256: 5d0dcafab59560d3b9e8b8915de67094385fdc7b32fc0926bd0baf1ed232c1ce
evidence_after_deploy: Attach the verified graph manifest, exact reader revision and path disposition with the legacy checkout disconnected.

## Objective

Move routine readers of rules, decisions and lessons off the data checkout with a complete, read-back-verified Omnigraph projection.

## Decision sources

Apply router rule 9.19 (D-4702, D-5080, D-5200) and the later accepted D-7229 ruling. The keeper is authoritative for plans, specs and decisions. Omnigraph serves rules, decisions and lessons for routine readers after migration as a searchable projection with provenance and supersession. A decision proof that authorizes a write must bind the authoritative keeper decision and revision. The digest's archive condition requires complete path disposition. `rust/og-memory/src/lib.rs::validate` and `approved_schema.rs` define the existing writer and schema boundary. The base validated kinds do not include Lesson, so add and approve its typed representation through the same schema mechanism before publishing Lesson rows.

## State and ownership

The operator pins a data-repository source revision and an input inventory. Capture `router/DECISIONS.md`, the decision index named in the digest, the authoritative decision ledger backing that index, and tracked LESSONS material. At the observed data main the markdown ledger is tracked at `router/docs/decisions-log.md`, with `router/docs/LESSONS.md` and the full October 2026 lessons archive under `archive/`. The TSV index lacks a tracked entry at that revision. Reconstruct a candidate index only by the verified existing index inputs and verify D-id and source coverage against the ledger, or block cutover if the actual index cannot be reconciled. Historical lessons and numeric rule sections remain distinguishable. The inventory records canonical key, kind, original revision and row location, supersession, normalized content hash and state. Conflicting normalized keys or ambiguous active revisions stop preflight.

Authorize publication through `og-memory` only. Use stable IDs per canonical rule, D-id and lesson key, with deterministic synthetic keys for archived lessons that never had one. Import history and typed supersession, preserve exact references and assign active status from the source, never ingestion order. Record progress by verified read-back receipt at its graph commit. The importer can resume following any partial failure using the same envelopes. An unknown or unverified result stays pending until reconciled by the existing writer. A manifest becomes eligible for reader cutover only after every required key and link reads back at a common verified revision with the expected counts and hashes.

## Call paths

Add an offline plan and verified apply command to `og-memory`; expose typed fetch of exact rule and D-id, search for lessons and a versioned bundle for context indexing. Update the D-id resolver used by keeper evidence and router-facing lookups. Make ordinary reads use the projection and verify keeper provenance for decision authority. Move the callable behavior of `src/plangraph/keeper/evidence_decisions.py` behind the Rust resolver with a single allowed Python call line, preserving existing support for exact GO binding and error classes until its callers move. Pin transport callers to the validated source revision. A stale, ambiguous or unavailable decision source refuses authority.

Use the same versioned bundle in `rust/pg-ctx/src/nav/build.rs::build` and preserve section/D-id navigation and line locators from `nav/markdown.rs`. Existing explicit rules-file mode stays available for offline fixture builds. Switch the router skills and current-truth order in `AGENTS.md` and document graph outage behavior. The runtime path no longer reads the data checkout. Keep the repo's independent checked-in lesson catalog and `plangraph lessons seen` keeper write scoped to their existing project functions. Where data lesson search is used, replace the external file reader with the shared typed query. Keep a table of every reader, old source and replacement command, including refresh preview, router skills and any scheduled readers. Verify owner claims before deleting or switching generated adapters.

Enumerate all tracked paths at the pinned data revision and record keeper, Omnigraph, plangraph code, or delete, with owner and verified locator. Include executable migration work owned by the installer and other data cleanup items. The archive gate uses the inventory with zero unassigned and zero unverified active paths. Keep the data checkout read-only during verification, and defer archival to its own item.

## Reuse

Use `rust/og-memory/src/commands.rs::run`, `lib.rs::validate`, the existing import and read-back modules, read-only query transport, normalized memory envelopes and supersession machinery. Use the scope distinctions in `docs/og-memory-contract.md`. Reuse `rust/pg-ctx/src/nav/build.rs` and the keeper evidence entry in `src/plangraph/keeper/evidence.py::DecisionVerifier` at the decision verifier. Avoid direct graph writes or parallel index stores.

## Tests

Rust import fixtures exercise duplicate/reordered runs, a colliding D-id, stable history/supersession, a missing expected index, partial publication, and retry/read-back. Assert offline preflight performs no write and fails incomplete parity. Rust resolver fixtures reject wrong type, wrong authority or stale revision and preserve exact GO identity. Context fixture resolves a rule and a D-id while the data checkout is absent, and lesson search yields expected results at a pinned revision. The archive checker fixture rejects a single unassigned path, an active path with absent readback and a still-live data-dependent reader. Preserve decision lookup parity by reading the Python evidence tests first and carrying affected cases into Rust.

## Non-goals

Changing a ruling, making a projection the authority over a keeper decision, or archiving the data repository in this item.

## Acceptance

Run the Rust importer, context and resolver suites. Attach the pinned manifest, verified graph revision and receipts, reader cutover evidence with the data checkout disconnected, and complete archive disposition. Hold cutover on missing provenance or incomplete revalidation. Keep authority checks against the keeper throughout.
