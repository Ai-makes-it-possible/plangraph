# REQUEST-RECORD

- plan_source. Supplied keeper contract, as recorded in this item's reviewed batch draft. SHA-256 7a0d7d8d405e9905ae4a9059dd910665ad0270af4351d367f94942623bd89d13
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. d0d091033a99f0c29910a5583100cd555cc8375800ca7c46ded416808c89922e
- tree SHA-256. 9067b3bbce0037fedd7ec43a934582dfc937aae24c417008f21ec00f8e19e48c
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

## Entry points

- E1. Approved Rust keeper migration on an existing database.
- E2. Authorized request create and deduplication.
- E3. Authorized request conversion under a retry.
- E4. Request conversion rollback and retry.

## Tests

The entry marker `changed` identifies an acceptance change in the spec renderer. The tree labels the corresponding test implementation as new.

- X1. E1, changed. cargo target keeper_requests::request_migration_preserves_existing_keeper. Asserts B1's observable result. File `rust/plangraph-cli/tests/keeper_requests.rs`.

- X2. E2, changed. cargo target keeper_requests::request_dedup_returns_canonical_record. Asserts B2's observable result. File `rust/plangraph-cli/tests/keeper_requests.rs`.

- X3. E3, changed. cargo target keeper_requests::request_convert_retry_creates_once. Asserts B3's observable result. File `rust/plangraph-cli/tests/keeper_requests.rs`.

- X4. E4, changed. cargo target keeper_requests::request_rollback_preserves_planned_state. Asserts B4's observable result. File `rust/plangraph-cli/tests/keeper_requests.rs`.

## Non-goals

Keep plan revision policy in PLAN-RECORD-FIELDS and apply authority in PLAN-APPLY-GATE. Leave `kind=request`, GitHub Issues intake and UI changes outside this item.

## Acceptance

The card command runs X1 through X4 against the approved migration fixture with zero required skips. A query computes time from created to items active using persisted UTC timestamps. Obtain the required design review and schema deployment approval.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Migrate a populated pre-change keeper database through the approved migration entry point twice. Verify the new table and preservation of items and event sequences. | X1 |
| B2 | E2 | Submit equivalent source and normalized text concurrently. Assert one canonical ID, links to that ID on duplicate responses, preserved first raw text and isolation across distinct approved identities. | X2 |
| B3 | E3 | Lose the first successful response then submit the same plan revision and item batch again. Assert original keys and single item events, and query the unchanged activation interval. | X3 |
| B4 | E4 | Force failure inside the ordinary item transaction, then retry. Assert no partial conversion or activation timestamp, and reject unauthorized or conflicting conversions. | X4 |

Run the card's `check_cmd` from the repository root. Every named test must report its own passing result. A missing, filtered or ignored test fails the command.

## Questions

The listed defaults are proposals for the owner to confirm before dispatch.

- Q1. Which Rust keeper prerequisite owns migration and transaction-capable item creation? Default. Approve a prerequisite port and rebind the request card to its migration, authorized API and transactional create seams. Option. Approve a single keeper port scope that includes these seams and replace this provisional file set before dispatch.

- Q2. What is the deduplication identity and canonicalization? Default. Use project plus source kind, stable source reference and whitespace-normalized text while preserving case and punctuation. Option. Use an operator-approved canonicalization and supply equivalence and separation fixtures.

- Q3. Is migration required for both configured storage backends? Default. Cover each backend that remains supported by the approved Rust migration path. Option. Approve a PostgreSQL-only request lifecycle and explicit refusal for other stores.
