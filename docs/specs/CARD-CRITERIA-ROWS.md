# CARD-CRITERIA-ROWS

plan_source. Supplied keeper digest for `plangraph:CARD-CRITERIA-ROWS` in batch sb19-1102.
base commit. `00bd13543`.
card SHA-256. `7e0d8e4cbbf1c0a57636f5cf04e43653f58862762c70105a349b62c93f7cb518`.
tree SHA-256. `2d192ebde79e16a7f362f5fedd73955b47f6f0a457c5d7537b59538820ffa7d9`.
evidence_after_deploy. Record one deployed legacy row, one new row with criterion evidence and a deferred check that blocks close.

## Objective

Persist checkable criterion rows and render their compact done summary while preserving legacy card reads.

## Decision sources

D-5174 defines row-backed criteria. D-6117 and D-6329 and the 19 November amendment replace the old Python test target with Rust. The companion plan lists check references such as a check index with an optional exact test name, and illustrates anti as a boolean marker. Use those field shapes with the supplied done behavior. PLAN-LINT owns its dependency checks. Current storage reads plain criteria through `src/plangraph/keeper/store_cards.py:118` and the native define entry starts at `rust/plangraph-cli/src/keeper_define.rs::run`.

## State and ownership

The Keeper stores structured rows as JSON with stable unique criterion IDs. Preserve the legacy free text for rows without the new JSON column populated. For enrolled new items derive the done summary from the validated rows on read, with a deterministic bound of 600 characters. Preserve evidence association by criterion ID across edits. Accept code, judged and attested classes and code, glance, judge and human stages, with the documented anti field and check_ref included in the row. Refuse an enrolled submission with only judged or attested criteria using no_code_row. An unavailable tool or host yields defer, never a passing row. Close checks current criterion evidence and blocks on defer.

## Call paths

Wire validation to native define and update regardless of CLI, HTTP or batch entry, and persistence to the Keeper transaction. The native close path must enforce row state and match evidence to the current criterion identity. Project the derived done summary through the ordinary item and card read paths. Record migration version on both supported database engines.

## Reuse

Reuse the existing native define door and the dependency-owned native Keeper persistence and evidence boundary. Use the existing local and PostgreSQL Keeper fixtures in `rust/test_support/keeper_postgres.rs:1` and `rust/plangraph-cli/tests/keeper_storage_schema.rs:1` after checking visibility from the new integration test.

## Tests

| ID | Test | File | Status | Entry point and expected result |
| --- | --- | --- | --- | --- |
| E1 | `criteria_round_trip_and_render_bounded_done_summary` | `rust/plangraph-cli/tests/card_criteria.rs` | new | Define and read through Keeper on both storage fixtures, checking exact row JSON, evidence by id and bounded derived summary. |
| B1 | `criteria_requires_a_code_row` | `rust/plangraph-cli/tests/card_criteria.rs` | new | Submit judged-only and attested-only cards and assert no_code_row and unchanged storage. |
| X1 | `criteria_defers_unavailable_checks_and_blocks_close` | `rust/plangraph-cli/tests/card_criteria.rs` | new | Run with a missing tool and unavailable host, then attempt close and check the defer state and refusal. |
| X2 | `legacy_card_criteria_remain_readable_after_migration` | `rust/plangraph-cli/tests/card_criteria.rs` | new | Upgrade a legacy database and verify its original done text on read. |

## Non-goals

Keep free-text legacy reads supported and keep the implementation and tests in Rust.

## Acceptance

Run from the checkout root.

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test card_criteria
```

Before implementation bind the native server routes and migrations to this card. Verify real Keeper persistence and close behavior with both database engines.

## Open questions

- Q1. Which native Keeper migration and transactional hooks are available for define, edit, evidence and close? Options are extend the PLAN-LINT-owned native path, or schedule an explicit Rust port first. Default is to hold claim until the native server write set is verified and recorded.
