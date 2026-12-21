# AB-REPLAY-DECK

plan_source: Supplied AB-REPLAY-DECK digest, operator-approved plan change D-6329, and PG-ATTEMPT-OUTCOME prerequisite.
base commit: 00bd13543
card SHA-256: ed8f2d0f1923402665bfacc411d04aa2a1f2f9bf722570f56dcccd1076f715df
tree SHA-256: 8f680c6ecea2989608499c82cc1942eaf2f840a84443cd5c2e5080ad78d4568d
evidence_after_deploy: Retain the deck manifest revision, provenance, exact arm definitions, dry-run and real run receipts, seeded defect checks, identical-arm comparison and one non-Claude result.

## Objective

Replay a versioned deck of at least 40 landed cards and 10 held-out cards as paired spawner arms with one recorded result per card and arm.

## Decision sources

Bind each deck row to a landed Plan-Item commit and its verified reconstruction base, a stable class and an ordinary card check. The original trailer names the item. Resolve and record its base from landed commit ancestry and available card metadata, refusing ambiguous merges. Never parse a base out of a trailer that lacks one. Load held-out checks only in the controller, outside arm prompts and checkouts. Treat leg, prompt digest, harness build and pin as arm inputs. Pair by row and immutable run identity and report discordant pair counts for McNemar. Preserve the attempt schema owned by PG-ATTEMPT-OUTCOME.

## State and ownership

Version the deck and record row, arm and attempt identity durably before starting. Use isolated disposable worktrees on the same base for each arm, with no landing capability in the replay environment. Persist agnostic pass/fail, infra status and raw spawner result separately. A controller retry reuses the existing attempt identity and reconciles any lost reply before dispatch. No comparison silently drops a missing, crashed or invalid pair.

## Call paths

E1 validates deck and holdout boundaries before making attempts. E2 calls the existing spawner CLI from the new replay CLI, executes the landed check then the held-out check in the controller, and records normalized outcomes through the existing pg-spawnd project-spawn-attempt command. E3 produces paired counts and a stable identity output that CI, nightly or route-change callers can use. The existing baseline views consume the same normalized outcome schema.

For each mapping below, use the canonical fragment name from `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. The tree uses the fragment placeholder.

- `rust/plangraph-cli/src/bin/plangraph-replay.rs -> docs/operations/replay-deck.md`
- `rust/plangraph-cli/src/replay_deck.rs -> docs/operations/replay-deck.md`
- `rust/plangraph-cli/tests/replay_deck.rs -> docs/operations/replay-deck.md`
- `configuration/replay-deck.toml -> docs/operations/replay-deck.md`

## Reuse

Use the existing spawner CLI surface in rust/pg-spawnd/src/cli.rs. Its crate-private projection in rust/pg-spawnd/src/attempt_outcome.rs is called through that existing CLI, preserving one projection and allowing the driver to live in plangraph-cli. Use the worker-core disposable checkout API for local Git isolation.

## Tests

| Test | Entry | Case | File | Label | Named test or probe | Expected result |
| --- | --- | --- | --- | --- | --- | --- |
| X1 | E1 | B1 | `rust/plangraph-cli/tests/replay_deck.rs` | new | `deck_rejects_ambiguous_base_and_keeps_holdout_outside_arm` | Run the CLI against synthetic landed Git history and a missing or changed check. Prove the held-out check never enters arm inputs. |
| X2 | E2 | B1 | `rust/plangraph-cli/tests/replay_deck.rs` | new | `replay_records_one_attempt_per_row_arm_across_retry` | Drive two arms with a spawner fixture and an interrupted reply. Assert matching pinned heads, unique attempt records, disabled landing and cleanup of agent checkouts. |
| X3 | E3 | B2 | `rust/plangraph-cli/tests/replay_deck.rs` | new | `paired_report_counts_canaries_discordance_and_incomplete_rows` | Run deterministic matching, discordant, seeded-defect and missing-pair fixtures. Require exact pair counts and a failed acceptance for missing pairs or a missed canary. |

## Non-goals

Leave arm-specific rollouts and seat routing with the listed downstream consumers. No training or changes to existing outcome storage.

## Acceptance

Run the card command. Inventory at least 40 landed and 10 separate hold-out rows. Run plangraph-replay with two explicit arms and prove one attempt per pair key, every row's seeded defect fails a check, identical arms are within the approved noise bound, and at least one completed seat runs on a non-Claude leg.

```sh
sh -ec 'one() { result=$(cargo test --offline --locked --manifest-path rust/Cargo.toml -p "$@") || { printf "%s\n" "$result"; return 1; }; printf "%s\n" "$result"; printf "%s\n" "$result" | grep -Eq "^test result: ok[.] 1 passed; 0 failed; 0 ignored;"; }; one plangraph-cli --test replay_deck deck_rejects_ambiguous_base_and_keeps_holdout_outside_arm; one plangraph-cli --test replay_deck replay_records_one_attempt_per_row_arm_across_retry; one plangraph-cli --test replay_deck paired_report_counts_canaries_discordance_and_incomplete_rows'
```

## Open questions

- Q1. Which class quotas and source range should the deck use? Options: stratify the latest eligible landed cards or use fixed per-class quotas over a named range. Default: freeze a balanced stratified manifest with all available required classes, subject to owner review.
- Q2. Where should held-out checks and replay-on-change scheduling live? Options: restricted controller inventory and the existing hygiene timer, or separate controller and scheduler rollout cards. Default: keep checks in restricted controller inventory and bind authorized scheduling in HYGIENE-NIGHTLY.
- Q3. What is the acceptance bound for identical arms? Options: a pre-registered discordance-rate bound plus McNemar report, or a larger approved sample with a confidence-bound rule. Default: pre-register the discordance-rate bound before running the deck.
