# The keeper's event fold and its terminal-lock check run in Rust; the Python fold and lock check become one call line each

- plan_source: Supplied brief for `plangraph:KEEPER-EVENT-FOLD-AND-TERMINAL-LOCK-IN-RUST`, parent `plangraph:ITEMS-CLOSE-BY-THEMSELVES-AFTER-HOST-SYNC`, and pipeline-plan-1095 at 18:02 UTC.
- base commit: `62f18469978f25f556aed14177049805cbded663`
- card SHA-256: 5bd9226b1276ae3f30a66cb7ba44513fa818b598d44a7db34b3f86d9e2ed2908
- tree SHA-256: aaf3c3fb2fb935783b43f818ce1541d2c6ea5541294ab42fdb1f31dea063fd6b
- evidence_after_deploy: Record the source and native artifact revisions, clean-environment import and admin verify results, and the offline snapshot parity receipt with the snapshot digest, sequence range, event count, item count and mismatch count. Keep item data and event payloads out of the receipt.

## Objective

Move `events.py::fold` and `Store._assert_unlocked` to Rust without changing the current replay or lock behavior. Retain each Python signature with an executable body of one call line. The remaining Python changes are deletions.

## Decision sources

D-7207 freezes Python. D-7344 and the 18:02 UTC order make this port the prerequisite for `plangraph:KEEPER-REVERT-FALSE-CLOSE`. Treat the base fold and lock as the parity oracle. The dependent recovery item adds the event semantics, authorization and database migration. The parent is `plangraph:ITEMS-CLOSE-BY-THEMSELVES-AFTER-HOST-SYNC`.

## State and ownership

- Replace `src/plangraph/keeper/events.py:83–325`'s replay logic and replay-only helpers with one Rust fold. Keep the original ordered event input, return a Python dictionary keyed by item, and append unknown-type diagnostics in order to the caller's optional list. Preserve all defaults, keyless and unknown behavior, malformed legacy payload behavior, exact cached JSON text, and event and evidence order. Read the declared registry `schema.py::EVENT_TYPES` in the binding and check it against Rust's handled and intentionally inert kinds in a Rust test. Keep event writing and hashing with their existing owner.
- Replace `src/plangraph/keeper/store.py:364–372`'s guard with one Rust entry point that takes the caller's connection and item. Preserve cancellation precedence, the existing three terminal types, the distinction between an event lock and the row's state, and the exact `Refused("locked", ...)` messages. Execute the indexed read through the given connection. The before-write check and under-transaction recheck keep their existing call positions and visibility, including of uncommitted writes. Propagate driver errors through the existing Python transaction.
- Keep `src/plangraph/keeper/schema_pg_baseline.py:150`'s `pgk_locked` and its triggers in PostgreSQL. They guard writes from every client, including direct SQL, inside the database transaction. Compare this predicate against Rust in fixture tests. The ten trigger sites at `schema_pg_baseline.py:175,178,181,184,189,192,195,200,203,206` cover event insert and evidence, dependent-edge and item insert/update/delete. Update triggers check both old and new keys. Their behavior, including the separate append-only guards, is part of the parity contract.
- Load an in-process PyO3 extension, `plangraph.keeper._state`, at the two one-line bridges. Export the two functions from one Rust library. Ship the extension beside the matching Python package, with an ABI supporting the deployed CPython range. Extend the existing Rust release artifact publication to carry a platform-specific extension with the candidate revision and digest. Use the same Rust staging routine to place it beside the matching source or installed package. Check both exported symbols with the target interpreter before the direct restart and deploy restart switch to that release. Rollback selects the matching checkout and extension. Use the same staging in local checks and CI before Python starts. Missing or incompatible artifacts fail preflight with the reason surfaced. Daemon, admin CLI, planner and test callers import the same module. The binding takes already materialized event rows or the existing DB connection. There is no per-call process or new connection.

## Call paths

At the recorded base there is **one production fold call** at `src/plangraph/keeper/events.py:369`. `cli_admin.py:323` invokes `store_support.py:188`, which calls `events.py:352`; replay uses ordered `read_events` at `events.py:67`, then checks cached items, evidence counts and shapes, token and criteria rows, and aliases. Chain verification at `events.py:328` continues to read the same event stream. The event API at `api.py:451` and changelog at `store_changelog.py:32` read the log without invoking `fold`. Ordinary item and graph reads continue to use the existing cache and projections.

There are **54 production lock calls** at the following base locations. Each call remains in place.

```text
src/plangraph/keeper/store_answer.py:37
src/plangraph/keeper/store_card_questions.py:37
src/plangraph/keeper/store_card_updates.py:331
src/plangraph/keeper/store_cards.py:126
src/plangraph/keeper/store_close.py:319
src/plangraph/keeper/store_close.py:346
src/plangraph/keeper/store_close.py:777
src/plangraph/keeper/store_create.py:209
src/plangraph/keeper/store_create.py:359
src/plangraph/keeper/store_create.py:473
src/plangraph/keeper/store_create.py:636
src/plangraph/keeper/store_create.py:836
src/plangraph/keeper/store_decision_close.py:99
src/plangraph/keeper/store_kind.py:41
src/plangraph/keeper/store_legacy.py:184
src/plangraph/keeper/store_ops.py:382
src/plangraph/keeper/store_rehome.py:83
src/plangraph/keeper/store_rehome.py:114
src/plangraph/keeper/store_reopen.py:50
src/plangraph/keeper/store_reopen.py:62
src/plangraph/keeper/store_review.py:196
src/plangraph/keeper/store_review.py:225
src/plangraph/keeper/store_review.py:501
src/plangraph/keeper/store_runs.py:680
src/plangraph/keeper/store_runs.py:690
src/plangraph/keeper/store_tokens.py:109
src/plangraph/keeper/store_tokens.py:114
src/plangraph/keeper/store_verbs.py:51
src/plangraph/keeper/store_verbs.py:65
src/plangraph/keeper/store_verbs.py:90
src/plangraph/keeper/store_verbs.py:104
src/plangraph/keeper/store_verbs.py:143
src/plangraph/keeper/store_verbs.py:217
src/plangraph/keeper/store_verbs.py:312
src/plangraph/keeper/store_verbs.py:326
src/plangraph/keeper/store_verbs.py:346
src/plangraph/keeper/store_verbs.py:353
src/plangraph/keeper/store_verbs.py:384
src/plangraph/keeper/store_verbs.py:415
src/plangraph/keeper/store_verbs.py:425
src/plangraph/keeper/store_verbs.py:478
src/plangraph/keeper/store_verbs.py:511
src/plangraph/keeper/store_verbs.py:523
src/plangraph/keeper/store_waiver.py:506
src/plangraph/keeper/store_waiver.py:551
src/plangraph/keeper/store_waiver.py:638
src/plangraph/keeper/store_waiver.py:672
src/plangraph/keeper/store_waiver.py:751
src/plangraph/keeper/store_waiver.py:779
src/plangraph/keeper/store_withdraw.py:40
src/plangraph/keeper/store_withdraw.py:65
src/plangraph/keeper/store_worker.py:237
src/plangraph/planner/phase_finish.py:170
src/plangraph/planner/phase_finish.py:186
```

There are 23 direct test fold calls at the base, including one embedded in a Rust fixture. They are listed below. `rust/plangraph-cli/src/keeper_policy/refresh_preview/scope/tests/release.rs:251` replaces the lock with a mock and makes no direct lock call. The preceding recovery handoff also adds a Rust diagnostic calling both entry points in `rust/plangraph-cli/tests/keeper_events/contract.rs::false_close_reverted_legacy_store_contract`.

```text
tests/test_keeper_active_edit_epoch.py:37
tests/test_keeper_close.py:179
tests/test_keeper_commit_closes.py:281
tests/test_keeper_commit_closes.py:294
tests/test_keeper_commit_closes.py:318
tests/test_keeper_commit_closes.py:388
tests/test_keeper_exec_ownership.py:87
tests/test_keeper_family_waiver.py:227
tests/test_keeper_fold_unknown_type.py:69
tests/test_keeper_fold_unknown_type.py:89
tests/test_keeper_fold_unknown_type.py:171
tests/test_keeper_fold_unknown_type.py:183
tests/test_keeper_fold_unknown_type.py:186
tests/test_keeper_fold_unknown_type.py:189
tests/test_keeper_legacy_state.py:345
tests/test_keeper_oversight_scope.py:2001
tests/test_keeper_set_kind.py:143
tests/test_keeper_tier_edit_claimed.py:67
tests/test_keeper_tiers.py:126
tests/test_keeper_two_reviewers.py:124
tests/test_keeper_waiver.py:257
tests/test_keeper_x6c1.py:146
rust/plangraph-cli/tests/keeper_events/postgres_regressions.rs:124
```

## Reuse

Use the existing PyO3 version and the existing connection adapter in `src/plangraph/keeper/db_pg.py::PgConnection`. Use the existing release builder and atomic publication in `rust/plangraph-cli/src/host_sync_release/build.rs`, both restart paths in `keeper_restart.rs::restart` and `keeper_deploy.rs::Deploy::run`, and the existing Python check environment in `fast_check_python.rs`. Hash chains, derived evidence comparisons, alias replay, token replay and criteria verification stay with their current owners. Use `pg-keeper-backup restore-test`'s restore tooling to prepare the isolated snapshot copy.

## Tests

1. `keeper_state_bindings_use_installed_extension` starts a clean interpreter with the staged package and exercises both original Python entry points. Test missing or mismatched native artifacts at preflight and restoration of the previous release artifact pair.
2. `keeper_fold_matches_python_snapshot_item_by_item` restores an authorized live event-history snapshot copy in isolated PostgreSQL. With live connectivity disabled, export events once in sequence order from the copy. Run the pinned base Python fold and Rust on the same ordered rows. Require identical item-key sets, every field for every item, nested evidence order, stored JSON text and ordered unknown diagnostics, and compare the integrity problem list. Record base and candidate revisions, snapshot digest and last sequence, and counts of events, items and mismatches. Keep the copy, oracle output and mismatch payloads local to the isolated run. A synthetic sequence stresses unknown and keyless events, out-of-order input handling consistent with the base, Unicode and legacy omissions. Preserve the existing behavior tests. Replace the source-AST fold-coverage guard in `tests/test_keeper_fold_unknown_type.py:129–155` with a Rust registry coverage test before deleting the Python AST case. Replace the stale source-AST store gate check in `tests/test_keeper_exec_ownership.py:52` with a behavior test covering state-changing kinds, including ownership boundaries.
3. `keeper_terminal_lock_matches_postgres` exercises open, cancelled, review-passed, decision-closed and answered items and a done row without a terminal event. Compare Python baseline messages and verdicts with the Rust entry point. Probe database refusals on event, evidence, edge and item writes, including old/new key moves and SQL writes outside the store. An uncommitted terminal event in a fixture transaction must be visible to the Rust guard using that connection. Roll back the transaction and verify that the next check reads the new state.
4. Re-run lease, evidence, legacy-state, rehome, run and review regressions through the wrappers. Run `false_close_reverted_legacy_store_contract` explicitly after the dependent recovery adds its event. This port alone preserves the base behavior for unknown event types.

Risks include Python/Rust drift on legacy nulls, JSON text and iteration order, a second connection missing uncommitted state, differences between the application guard and the SQL trigger, and stale native artifacts loaded after a checkout switch. Exact offline parity, transaction tests and clean startup probes cover these risks.

## Non-goals

Keep existing keys, schemas, event semantics, HTTP shapes and authorization rules. Limit this item to porting the fold and the application lock. Recovery itself and writes to a live Keeper belong to separate work.

## Acceptance

The two Python bodies each contain one call line. Show each new Rust test fail on the base or on a planted divergence before it passes through the installed artifact. The offline snapshot comparison reports zero divergences item by item and foreground admin verify emits the same result as the base. The Rust guard and PostgreSQL fixtures agree on the terminal contract.

Estimate **1,000–1,300 changed lines across Rust, packaging and Python deletions, 18–28 engineering hours**. Budget about 300 lines for removing Python logic and superseded AST checks, 350–500 for the native fold, guard and binding, 250–350 for tests and offline parity, and 100–150 for building, staging and preflight.
