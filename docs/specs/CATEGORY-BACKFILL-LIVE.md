# CATEGORY-BACKFILL-LIVE

- plan_source. Supplied keeper digest for `plangraph:CATEGORY-BACKFILL-LIVE` in batch sb19-1102. SHA-256 of the reviewed input 1adb2f627f0a0f08ff1439eef8f6f3d99add2192455065886d8ef8581a7f45ce
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 19966489d025f52ca3ab6551c81a90a75edae510ac490b803bf1ad6a2ceca815
- tree SHA-256. 554ef29840c2155737c9dba3cbf263415b598bc1991d5418084bee39031b5330
- evidence_after_deploy. Retain backup receipt, rule version, before and after counts, sampled review, applied transaction receipt and unresolved count or zero.

## Objective

Classify nonterminal Keeper items using auditable rules and a sampled review before committing one category batch.

## Decision sources

**Claim status: UNCLAIMABLE.** CATEGORY-RANK-CORE native category API and coherent snapshot required. The card stays out of READY until the owner lands the prerequisites and the packet is amended.

D-6826 assigns ordered deterministic key-and-track matching and sampled model review. The historical category change at `2471b9378`, file `src/plangraph/keeper/store_metrics.py`, defines eleven first-match rules. The canonical order is in CATEGORY-RANK-CORE. Feature is the eleventh of twelve rank seeds and has no deterministic rule. Port the exact case-insensitive expressions in their original order. Treat the historical anchor as source material distinct from the pinned main APIs.

## State and ownership

Read candidate rows and the authoritative event watermark `base_seq` from the same Keeper snapshot. Dry-run only derives the proposed operations and remainder. In sorted key order sample every twentieth proposed model row. Bind the audited apply to that same `base_seq`. Reuse `src/plangraph/keeper/store_ops.py::_check_base_seq`, which atomically checks for events newer than the watermark on touched keys. A concurrent edit on any touched key rejects the whole batch before applying an operation. An unrelated key’s newer event does not reject the batch. Neither `epoch` nor catalog revision guards a general definition edit. Keep authorization, backup, rule or review provenance, and per-row disposition. Report protected nonterminal rows and the final uncategorized count.

## Call paths

Read an authenticated coherent snapshot from CATEGORY-RANK-CORE's native service. Build one `base_seq`-bound category-edit batch. Use the existing atomic live apply request at `src/plangraph/keeper/api_routes.py::_apply_ops` with `dry_run=true` for the transactional preview, and the same request and base sequence with `dry_run=false` after approval. The offline check at `rust/plangraph-cli/src/main.rs:53` may lint the file shape only. Never use per-op mode. `tools/apply_batch.py:350` refuses that mode for base-sequence-bound inputs.

- E1. Exercise `category_backfill_dry_run_classifies_keys_and_tracks_without_writes` at its entry point described below.
- E2. Exercise `category_backfill_batch_refuses_changed_or_terminal_rows` at its entry point described below.

## Reuse

A legacy no-growth ceiling records a file already above the 400-line guidance at the pinned base. In that file make only in-place replacements or extractions, with no net growth. Keep added behavior in the scoped bounded files. A lower specific ceiling in the tree governs a file being split by this slice.

Reuse CATEGORY-RANK-CORE’s category field and ensure its native edit/apply integration preserves the existing base_seq semantics. Put the category-free batch preview fixture alongside the existing stateful apply freshness checks. The model pass remains a routed operation outside Keeper.

## Tests

Every named test below is new. The renderer’s `changed` marker applies to every test added by this implementation. The per-test annotation gives the file status.

- X1. E1, changed. cargo target category_backfill::category_backfill_dry_run_classifies_keys_and_tracks_without_writes. Asserts B1's outcome. `rust/plangraph-cli/tests/category_backfill.rs` (new test, new file).
- X2. E2, changed. cargo target category_backfill::category_backfill_batch_refuses_changed_or_terminal_rows. Asserts B2's outcome. `rust/plangraph-cli/tests/category_backfill.rs` (new test, new file).

## Non-goals

Publish the details in the focused category guide in the tree. Leave the shared Keeper guide outside this slice’s write set.

Keep production scheduling and model classification inside existing routed operations.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Drive the CLI on a revisioned fixture and verify exact edits, provenance and remainder plus unchanged storage. | X1 |
| B2 | E2 | Submit a real authenticated dry-run batch and apply after a touched-key edit on a second connection. Assert atomic conflict and preservation of both the human edit and untouched category values. Verify a new untouched-key event is allowed. | X2 |

Run the card check from the checkout root.

```sh
# X1 category_backfill_dry_run_classifies_keys_and_tracks_without_writes
# X2 category_backfill_batch_refuses_changed_or_terminal_rows
if true; then printf '%s\n' 'UNCLAIMABLE - CATEGORY-RANK-CORE native category API and coherent snapshot required' >&2; exit 1; fi
```

The activation check must run each named executable case with its exact target and test filter and require a passing result for each X row before release.
After core lands and its paths and event watermark are verified, run cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test category_backfill. Live closure also requires the authorized backup, sampled review, single apply receipt and fresh categories readback.

The heldout check carries the same hold. At activation replace it with an independent regression for this card’s declared risks and require a named passing result.

## Open questions

- Q1. How should active items and goal/gate records be handled in the live batch? Options are retain the historical protections and report each remaining record, or approve separate category edits after owner authorization. Default is retain protections and report every skipped record in the final count.
- Q2. Which D-id and approved model leg authorize backup and apply? Options are one specifically approved router operation with the current inexpensive leg, or remain at dry-run. Default is dry-run until a D-id and backup owner are recorded.
