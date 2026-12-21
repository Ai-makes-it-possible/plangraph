# AB-REPLAY-DECK

plan_source: Supplied AB-REPLAY-DECK digest, operator-approved plan change D-6329, and PG-ATTEMPT-OUTCOME prerequisite.
base commit: 00bd13543
card SHA-256: cf6d79cee36cf297dad6e287c7940fb107f21ff00ae5a498b2b1e2655cceb07c
tree SHA-256: b4c5aea3620a7a1506f1a605ce336fa5f67129b49d3a926d640dd381c7ebc2af
evidence_after_deploy: Retain the deck manifest revision, provenance, exact arm definitions, dry-run and real run receipts, seeded defect checks, identical-arm comparison and one non-Claude result.

## Objective

Replay a versioned deck of at least 40 landed cards and 10 held-out cards as paired spawner arms with one recorded result per card and arm.

## Decision sources

Bind each deck row to a landed Plan-Item commit and its verified reconstruction base, a stable class and an ordinary card check. Resolve each landed Plan-Item trailer to a canonical project item key with a card in the authorized replay Keeper scope. Bind held-out rows to existing canonical card keys in that same scope and give them distinct deck row IDs. Validate all keys against Keeper before dispatch and pass the canonical key as the spawner card's item_key. The deck row ID and arm stay in the replay receipt. See rust/pg-spawnd/src/records.rs:18 and :41–60 and src/plangraph/keeper/store_card_updates.py:54–61. Resolve and record its base from landed commit ancestry and available card metadata, refusing ambiguous merges. Never parse a base out of a trailer that lacks one. Load held-out checks only in the controller, outside arm prompts and checkouts. Treat leg, prompt digest, harness build and pin as arm inputs. Pair by row and immutable run identity and report discordant pair counts for McNemar. Preserve the attempt schema owned by PG-ATTEMPT-OUTCOME.

## State and ownership

The replay controller owns one versioned ledger in its private run state, keyed by deck revision, row ID and arm. It reserves the key under a controller lock before dispatch and records the stable launch identity. After a lost reply it queries the existing spawner record before retrying. Atomically update the receipt with the run ID, pinned base, ordinary and held-out check outcomes and publication acknowledgment. Use rust/worker-core/src/run/record_io.rs::atomic_write_private. Keep each arm checkout disposable and use the same pinned base. The authorized replay Keeper owns normalized spawn attempts in its existing attempts table. It de-duplicates by attempt_id, as shown in src/plangraph/keeper/schema.py:64 and src/plangraph/keeper/store_card_updates.py:29–63. Keep replay attempts in the authorized evaluation scope rather than contaminating production comparisons.

## Call paths

E1 validates deck provenance, card registration and holdout boundaries. E2 calls the existing spawner, executes the ordinary and held-out checks in the controller, and submits the normalized terminal outcome through the existing Keeper record_spawn_attempt API. The pg-spawnd project-spawn-attempt verb is a pure projection (rust/pg-spawnd/src/attempt_outcome.rs::project and ::execute). A null response keeps the receipt pending. The UNPROJECTABLE_EXIT response or a null or mismatched card_key on a terminal projection records a named incomplete result and fails deck acceptance. Use the existing delivery authority for a run already delivered, and verify its Keeper row by attempt ID before marking the replay receipt complete. E3 reads the receipt ledger and reports paired counts, including incomplete rows.

For each mapping below, use the canonical fragment name from `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. The tree uses the fragment placeholder.

- `rust/plangraph-cli/src/bin/plangraph-replay.rs -> docs/operations/replay-deck.md`
- `rust/plangraph-cli/src/replay_deck.rs -> docs/operations/replay-deck.md`
- `rust/plangraph-cli/tests/replay_deck.rs -> docs/operations/replay-deck.md`
- `configuration/replay-deck.toml -> docs/operations/replay-deck.md`

## Reuse

Use rust/pg-spawnd/src/cli.rs:191 for normalization, src/plangraph/spawner/notify.py::retry_spawn_attempts for the existing delivery contract and src/plangraph/keeper/api_routes.py:593 for the authenticated write. Follow its acknowledgment and duplicate semantics from the Rust controller. Use rust/worker-core/src/work_copies/disposable.rs::Disposable::create for local Git isolation. Register the new plangraph-cli binary in deploy/manifest.toml and document its deployment disposition in deploy/systemd/README.md. Use the existing coverage test at rust/plangraph-cli/tests/deploy_manifest.rs:38.

## Tests

| Test | Entry | Case | File | Label | Named test or probe | Expected result |
| --- | --- | --- | --- | --- | --- | --- |
| X1 | E1 | B1 | `rust/plangraph-cli/tests/replay_deck.rs` | new | `deck_rejects_ambiguous_base_and_keeps_holdout_outside_arm` | Use a merge with two eligible reconstruction parents and missing disambiguation. Require a named refusal before either arm starts. With explicit valid provenance accept the exact selected parent, refuse missing or changed checks, and prove the held-out check never enters arm inputs. |
| X2 | E2 | B1 | `rust/plangraph-cli/tests/replay_deck.rs` | new | `replay_records_one_attempt_per_row_arm_across_retry` | Drive two arms through spawner and Keeper fixtures. Drop a reply after the attempt is stored and require exactly one Keeper row per run and one durable receipt per arm after retry. Check pinned heads, valid card keys, disabled landing and checkout cleanup. Exercise non-terminal null, unprojectable exit and invalid or mismatched projected keys, with no successful publication or paired result for those inputs. |
| X3 | E3 | B2 | `rust/plangraph-cli/tests/replay_deck.rs` | new | `paired_report_counts_canaries_discordance_and_incomplete_rows` | Run deterministic matching, discordant, seeded-defect and missing-pair fixtures. Require exact pair counts and a failed acceptance for missing pairs or a missed canary. |

## Non-goals

Leave arm-specific rollouts and seat routing with the listed downstream consumers. No training or changes to existing outcome storage.

## Acceptance

Run the card command. Inventory at least 40 landed and 10 separate hold-out rows. Run plangraph-replay with two explicit arms and prove one attempt per pair key, every row's seeded defect fails a check, identical arms are within the approved noise bound, and at least one completed seat runs on a non-Claude leg.

```sh
sh -ec 'one() { result=$(cargo test --offline --locked --manifest-path rust/Cargo.toml -p "$@") || { printf "%s\n" "$result"; return 1; }; printf "%s\n" "$result"; printf "%s\n" "$result" | grep -Eq "^test result: ok[.] 1 passed; 0 failed; 0 ignored;"; }; one plangraph-cli --test replay_deck deck_rejects_ambiguous_base_and_keeps_holdout_outside_arm; one plangraph-cli --test replay_deck replay_records_one_attempt_per_row_arm_across_retry; one plangraph-cli --test replay_deck paired_report_counts_canaries_discordance_and_incomplete_rows' && cargo test --offline --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test deploy_manifest
```

## Open questions

- Q1. Which class quotas and source range should the deck use? Options: stratify the latest eligible landed cards or use fixed per-class quotas over a named range. Default: freeze a balanced stratified manifest with all available required classes, subject to owner review.
- Q2. Where should held-out checks and replay-on-change scheduling live? Options: restricted controller inventory and the existing hygiene timer, or separate controller and scheduler rollout cards. Default: keep checks in restricted controller inventory and bind authorized scheduling in HYGIENE-NIGHTLY.
- Q3. What is the acceptance bound for identical arms? Options: a pre-registered discordance-rate bound plus McNemar report, or a larger approved sample with a confidence-bound rule. Default: pre-register the discordance-rate bound before running the deck.
