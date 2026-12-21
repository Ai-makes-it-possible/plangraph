# CATEGORY-BACKFILL-LIVE

plan_source. Supplied keeper digest for `plangraph:CATEGORY-BACKFILL-LIVE` in batch sb19-1102.
base commit. `00bd13543`.
card SHA-256. `2b1824a5b9957b5d19f3fc310fb0919f0551895acaffd1de7c7bd4e43e09ea78`.
tree SHA-256. `bcd65be8f381bdd9e0bacfe2bb359255f5e4fd37078ee6e034853c81888729a5`.
evidence_after_deploy. Retain backup receipt, rule version, before and after counts, sampled review, applied transaction receipt and unresolved count or zero.

## Objective

Classify nonterminal Keeper items using auditable rules and a sampled review before committing one category batch.

## Decision sources

D-6826 assigns deterministic rules and sampled model classification to this lane after CATEGORY-RANK-CORE. ITEM-CATEGORY-RANKED supplies per-row provenance and conflict protection. Its former broad backfill coverage is implemented here through the core category contract. A reviewed sample is every twentieth row of the proposed model output. The retained Round 2 category commit has the twelve-category variant of the case-insensitive, first-match key and track rules. In precedence order its rule outputs are security, network, telemetry, speed, efficiency-tokens, efficiency-quality, reliability, bug-fix, planning, ui-ux and cleanup. Port the exact match expressions from that reference and send unmatched records to the sampled pass.

## State and ownership

Read one revisioned snapshot of nonterminal, uncategorized plangraph items. Generate deterministic edits keyed on item key and track and return the remainder. Dry-run writes no Keeper data. Add only the remainder to the approved model classification; sort by stable key before sampling. Validate category and expected item revision for every row and retain rule ID or sampled model provenance. Reject stale or newly categorized items through the native batch contract and regenerate/review on conflict. Apply one authorized batch after an operator-approved backup. Explicitly report nonterminal records protected by active ownership or goal/gate class with their disposition, so the final count covers the whole nonterminal project.

## Call paths

Expose backfill-categories through the native Keeper tool boundary after core lands. Use the apply-batch preview entry from `rust/plangraph-cli/src/main.rs:53` and the existing authorized live batch for the final edit. Use the Keeper deployment entry at `deploy/manifest.toml:194` for scope readback and the installed backup procedure documented in `docs/keeper-backup.md:1`. The model pass remains a separate spawner run and its result is an input file, with no model call in Keeper.

## Reuse

Use CATEGORY-RANK-CORE's transaction and category validation, existing batch evidence and current Keeper categories counts. The current read and output surfaces are `src/plangraph/keeper/store_metrics.py:1` and `src/plangraph/keeper/cli_output_verbs.py:1`.

## Tests

| ID | Test | File | Status | Entry point and expected result |
| --- | --- | --- | --- | --- |
| E1 | `category_backfill_dry_run_classifies_keys_and_tracks_without_writes` | `rust/plangraph-cli/tests/category_backfill.rs` | new | Drive the CLI on a revisioned fixture and verify exact edits, provenance and remainder plus unchanged storage. |
| B1 | `category_backfill_batch_refuses_changed_or_terminal_rows` | `rust/plangraph-cli/tests/category_backfill.rs` | new | Preview reviewed category edits with a concurrent update and verify atomic rejection and preserved human input. |

## Non-goals

Keep production scheduling and model classification inside existing routed operations.

## Acceptance

Run from the checkout root.

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test category_backfill
```

Bind the native Keeper routes from CATEGORY-RANK-CORE before claim. Live acceptance requires approved backup, reviewed sample, one apply receipt and fresh categories readback.

## Open questions

- Q1. How should active items and goal/gate records be handled in the live batch? Options are retain the historical protections and report each remaining record, or approve separate category edits after owner authorization. Default is retain protections and report every skipped record in the final count.
- Q2. Which D-id and approved model leg authorize backup and apply? Options are one specifically approved router operation with the current inexpensive leg, or remain at dry-run. Default is dry-run until a D-id and backup owner are recorded.
