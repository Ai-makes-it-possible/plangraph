# REQUEST-RECORD

- plan_source. Supplied keeper contract for `plangraph:REQUEST-RECORD`, pipeline-plan-1100 order of 2026-12-21 at 12.33 UTC.
- base commit. `00bd13543ca9aec5582899148e1b9d3462cb3acd`.
- card SHA-256. `02dfc1993b2fb179291ed3a48bfb5a75639dbe48c4006559620ff3960cb34b3a`.
- tree SHA-256. `e75f3b010415830ca6d4b0bfd16e771afe3f5089e69b905de1e89081c240ac05`.
- evidence_after_deploy. After approved schema rollout, capture an existing-store migration readback and a synthetic request activation interval.

## Objective

Store intake requests separately from keeper items and make conversion to planned items atomic and idempotent.

## Decision sources

D-6677 requires a strong-model design and an independent design review before an implementation writer begins. `src/plangraph/keeper/item_fields.py::check_kind` is the existing item-kind boundary. The December keeper-plan draft routes through Python schema and API changes. This spec supersedes that scope under D-7207. Confirm Q1 before authorizing a card for implementation.

## State and ownership

The keeper owns request identity and timestamps in a requests table. Persist ID, source kind and reference, raw text, normalized deduplication key, state, plan revision, review references and produced item keys. First submit creates `new`, then the lifecycle advances through `triaged`, `planned`, `items_active` and `closed`. Record first creation and activation times. Unique keys and an atomic state check serialize duplicates and conversion. A committed retry returns the original item keys. A conflicting revision or payload refuses. A failed or interrupted transaction leaves the request planned and creates no items.

## Call paths

The approved Rust owner must expose create, lookup, transition and conversion to authorized keeper callers. Only conversion may activate. Preserve normal create validation, dependency checks and events. `src/plangraph/keeper/store_create.py::_create` is the existing Python transaction boundary. Avoid reimplementing it in a standalone request client. This provisional write set covers the request slice after a Rust keeper seam is available. Bind it to real migration and API-owner files after the Q1 prerequisite and before dispatch.

## Reuse

Reuse the documented keeper migration process and the existing PostgreSQL fixture in `rust/test_support/keeper_postgres.rs::command`. `rust/plangraph-cli/src/land/keeper_schema.rs::SCHEMA_PATH` shows the current migration registry is frozen Python. Its matching Rust migration version reader and transaction-capable item creation must be available through the approved prerequisite.

Resolve each named docs-map placeholder to its exact fragment path when binding the implementation card. Use the trimmed source pattern as specified by `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path` and update the card and tree together.

- `docs-map.d/<fragment-for-keeper-requests>.map` maps `rust/plangraph-cli/src/keeper_requests.rs` to `docs/keeper-postgres.md`.
- `docs-map.d/<fragment-for-keeper-requests-test>.map` maps `rust/plangraph-cli/tests/keeper_requests.rs` to `docs/keeper-postgres.md`.

## Tests

The base has no requests table. The test suite requires the approved Rust migration and keeper transaction seam before it can pass.

- E1 · `request_migration_preserves_existing_keeper` · `rust/plangraph-cli/tests/keeper_requests.rs` · new. Migrate a populated pre-change keeper database through the approved migration entry point twice. Verify the new table and preservation of items and event sequences.
- B1 · `request_dedup_returns_canonical_record` · `rust/plangraph-cli/tests/keeper_requests.rs` · new. Submit equivalent source and normalized text concurrently. Assert one canonical ID, links to that ID on duplicate responses, preserved first raw text and isolation across distinct approved identities.
- B2 · `request_convert_retry_creates_once` · `rust/plangraph-cli/tests/keeper_requests.rs` · new. Lose the first successful response then submit the same plan revision and item batch again. Assert original keys and single item events, and query the unchanged activation interval.
- X1 · `request_rollback_preserves_planned_state` · `rust/plangraph-cli/tests/keeper_requests.rs` · new. Force failure inside the ordinary item transaction, then retry. Assert no partial conversion or activation timestamp, and reject unauthorized or conflicting conversions.

## Non-goals

Keep plan revision policy in PLAN-RECORD-FIELDS and apply authority in PLAN-APPLY-GATE. Leave `kind=request`, GitHub Issues intake and UI changes outside this item.

## Acceptance

The card command must run E1, B1, B2 and X1 against the approved migration fixture, with zero required skips. A query computes time from created to items active using persisted UTC timestamps. Obtain the required design review and schema deployment approval.

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test keeper_requests`.

## Questions

The listed defaults are proposals for the owner to confirm before dispatch.

- Q1. Which Rust keeper prerequisite owns migration and transaction-capable item creation? Default. Approve a prerequisite port and rebind the request card to its migration, authorized API and transactional create seams. Option. Approve a single keeper port scope that includes these seams and replace this provisional file set before dispatch.

- Q2. What is the deduplication identity and canonicalization? Default. Use project plus source kind, stable source reference and whitespace-normalized text while preserving case and punctuation. Option. Use an operator-approved canonicalization and supply equivalence and separation fixtures.

- Q3. Is migration required for both configured storage backends? Default. Cover each backend that remains supported by the approved Rust migration path. Option. Approve a PostgreSQL-only request lifecycle and explicit refusal for other stores.
