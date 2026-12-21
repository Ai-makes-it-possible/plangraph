# CARD-CONSOLIDATION-PASS-ALL-OPEN

plan_source. Supplied keeper digest for `plangraph:CARD-CONSOLIDATION-PASS-ALL-OPEN` in batch sb19-1102.
base commit. `00bd13543`.
card SHA-256. `64aabc43a389123e87ba06cc08bc0454fcd8fd22e9fd46b7e91feb2c07a39d2a`.
tree SHA-256. `d7dc680de718636e15fe25294a3fc41afd0f302abcaac089e0c3c7c0342ca4f7`.
evidence_after_deploy. Attach canonical and duplicate disposition table, before and after open counts, audited batch receipt and a real define preview showing the closest key.

## Objective

Consolidate duplicate open lanes through one audited router batch and require an explicit answer on high-similarity definitions.

## Decision sources

D-6386 and D-6389 direct a read-only planning pass across a frozen snapshot. LE-CONSOLIDATION-PASS covers lesson items; reuse prior dispositions where they remain valid. The supplied examples establish that root cause and owned capability, including acceptance obligations, identify a duplicate. Title similarity only proposes candidates.

## State and ownership

Produce a table with canonical key, duplicate keys, reason, done lines to fold, expected revision and proposed final edges. Use the existing twelve-entry list as candidates once supplied. A routing reviewer confirms dispositions. Apply one atomic router batch and read back each cancelled record's survivor. A survivor must stay live and retain valid dependency edges. Reconcile before and after counts against accepted dispositions and concurrent state. At define, compare against open items and emit the top three ordered candidates with scores and the threshold source. Above threshold require either duplicate_of with canonical key or not_duplicate. An affirmative duplicate answer records the relationship without creating a second independent lane. Stable ties use the key.

## Call paths

Read the open snapshot once for planning and through the authoritative transaction for define. Use the router batch command at `rust/plangraph-cli/src/router_batch.rs::run` and preview at `rust/plangraph-cli/src/apply_batch_dry_run.rs::run`. Wire the definition guard through `rust/plangraph-cli/src/keeper_define.rs::run` and its server counterpart for CLI, HTTP and batch defines. Retry after fresh validation if the compared snapshot changed.

## Reuse

Use the existing dry-run and batch outcomes, item audit events and exact key normalization. Preserve the current Keeper create entry `src/plangraph/keeper/store_create.py::create_items` by attaching the guard to its native transaction replacement.

## Tests

| ID | Test | File | Status | Entry point and expected result |
| --- | --- | --- | --- | --- |
| E1 | `repeated_open_title_requires_a_disposition_before_define` | `rust/plangraph-cli/tests/card_duplicates.rs` | new | Define a repeated title via Keeper and assert the prior key and stable top three, then submit not_duplicate and prove creation. |
| B1 | `duplicate_of_links_survivor_without_second_open_lane` | `rust/plangraph-cli/tests/card_duplicates.rs` | new | Submit a valid duplicate_of and a terminal or foreign key and assert recorded relationship and refusal respectively. |
| X1 | `consolidation_batch_preserves_done_lines_and_checks_revisions` | `rust/plangraph-cli/tests/card_duplicates.rs` | new | Preview and apply reviewed edits in a fixture, checking counts, survivor audit and a stale revision rollback. |

## Non-goals

Keep consolidation disposition under router authority. Related slices can retain separate contracts when their owners or acceptance differ.

## Acceptance

Run from the checkout root.

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test card_duplicates
```

Before implementation bind the server transaction paths. Closure includes the attached consolidation table, CI and review ACCEPT.

## Open questions

- Q1. How should similarity be scored and calibrated? Options are reuse an existing comparable scorer after measured fixture validation, or submit a deterministic normalized title scorer and threshold for approval. Default is a deterministic proposal with the historical twelve rows and close nonduplicates as calibration, pending router acceptance.
- Q2. Where is the canonical native define guard and retained merge table? Options are extend the existing native define transaction when available and use the supplied routing artifact, or land the Rust server port and recreate the candidate list from the frozen snapshot. Default is request the list and native integration paths before claim.
