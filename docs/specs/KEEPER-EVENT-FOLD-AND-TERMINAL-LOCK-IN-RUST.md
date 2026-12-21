# The keeper's event fold and its terminal-lock check run in Rust; the Python fold and lock check become one call line each

- plan_source: Supplied brief for `plangraph:KEEPER-EVENT-FOLD-AND-TERMINAL-LOCK-IN-RUST`, parent `plangraph:ITEMS-CLOSE-BY-THEMSELVES-AFTER-HOST-SYNC`, pipeline-plan-1095 at 18:02 UTC, and the first design review.
- base commit: `ccf0887f5691d1eb2b1a3271871dacdc8ebe7245`
- card SHA-256: f9dceb19dabd3293052072a473f16c3d401ebb3b3b4062dcee85ceb9627c77e8
- tree SHA-256: 00ba7ee63ccef444f7929278b160d134e3963c2443f5b7638fa42d0a6502d55b
- evidence_after_deploy: Record the source revision and artifact digest, platform and interpreter ABI for every package-shipping host-sync target, import and admin verify results, and the offline snapshot parity receipt with the snapshot digest, sequence range, event count, item count and mismatch count. Keep item data and event payloads out of the receipt.

## Objective

Move `events.py::fold` and `Store._assert_unlocked` to Rust without changing the current replay or lock behavior. Retain each Python signature with an executable body of one call line. Replace the two registry literals with one import each. All other Python changes are deletions.

## Decision sources

D-7207 freezes Python. D-7344 and the 18:02 UTC order make this port the prerequisite for `plangraph:KEEPER-REVERT-FALSE-CLOSE`. Treat the base fold and lock as the parity oracle. The dependent recovery item adds the event semantics, authorization and database migration. The parent is `plangraph:ITEMS-CLOSE-BY-THEMSELVES-AFTER-HOST-SYNC`.

## State and ownership

- Replace `src/plangraph/keeper/events.py:83–325`'s replay logic and replay-only helpers with one Rust fold. Consume events in caller order, preserve Python dict insertion order and append unknown diagnostics to the caller's list in encounter order. Operate on PyO3 `PyAny` objects for payload values, lookups and truth testing, including `released` in the `review_passed` branch. Use Python's `json.dumps` with sorted keys, compact separators and its default `ensure_ascii=True` for the cached text formerly produced by `events.py::_dump`. Preserve the base's defaults, exceptions and all other visible behavior. Keep event writing and hashing with their existing owner.
- Rust owns one event registry with a replay classification and a state-writing classification for each event. Export `EVENT_TYPES` as a tuple in its existing order and `STATE_EVENT_TYPES` and `INERT_EVENT_TYPES` as frozensets. Inert kinds include both explicit no-op branches and registered kinds with no fold branch. Preserve the existing member set of the state-writing registry. Delete the literals at `schema.py:42` and `store_card_values.py:44` and reexport the respective constants with one import line each. The existing export through `store_cards` keeps the ordering fence in `store_exec.py:190–211` on the same interface. Assert the handled/inert partition, state-writing subset and membership for every state assignment from Rust. The dependent recovery adds its one event to this registry and the state-writing set.
- Replace `src/plangraph/keeper/store.py:364–372`'s guard with one Rust entry point that takes the caller's connection and item. Preserve cancellation precedence, the existing three terminal types, the distinction between an event lock and the row's state, and the exact `Refused("locked", ...)` messages. Execute the indexed read through the given connection. The before-write check and under-transaction recheck keep their existing call positions and visibility, including of uncommitted writes. Propagate driver errors through the existing Python transaction.
- Keep `src/plangraph/keeper/schema_pg_baseline.py:150`'s `pgk_locked` and its triggers in PostgreSQL. They guard writes from every client, including direct SQL, inside the database transaction. Compare this predicate against Rust in fixture tests. The ten trigger sites at `schema_pg_baseline.py:175,178,181,184,189,192,195,200,203,206` cover event insert and evidence, dependent-edge and item insert/update/delete. Update triggers check both old and new keys. Their behavior, including the separate append-only guards, is part of the parity contract.
- Load one in-process PyO3 extension, `plangraph.keeper._state`, through the Python bridges and registry reexports. Build the CPython 3.11+ stable ABI extension per supported platform and architecture. Use the existing release stamp and receipt to bind the candidate source revision, extension digest and artifact platform/ABI. Stage it next to the matching source or installed package. `host_sync_release.rs::install_with` must use the same preflight for a local build, a transferred build and a reused receipt. Apply it to every host-sync target shipping the Python package, including non-Keeper targets and targets with no service restart. Probe the target interpreter and package path in a fresh process. Verify the functions and registry exports and import `events`, `store` and `planner.phase_finish` before the target becomes healthy. Refuse to activate an incomplete or incompatible package. Use the same stage and probe in both Keeper restart paths, local checks and CI. The rollout journal restores the previous checkout/package and its matching extension or removes the staged extension if the previous release had none. Readback checks the pair against its receipt.
- Deliver in two independently checkable stages in this item. First ship the passive extension artifact, receipt, preflight and rollback with the existing Python entry points still in service. Then cut over the fold, guard and registries together once the differential tests and the package-target matrix pass. Both stages use the same artifact path. No host may receive the registry imports before the matching artifact is available.

## Call paths

There is **one production fold call** at `src/plangraph/keeper/events.py:369`. `cli_admin.py::_cmd_verify` calls `store_support.py::SupportMixin.verify_integrity`, which delegates to `events.py::verify_integrity`. Admin verify is the only production entry to the fold. It uses ordered `events.py::read_events`, then checks cached items, evidence counts and shapes, token and criteria rows, and aliases. `events.py::verify_chain` continues to read the same event stream. `api.py::KeeperHandler._read` serves events through `store_changelog.py::ChangelogMixin.event_page` and changelog through `ChangelogMixin._changelog` without invoking `fold`. Serving live reads continues through the existing cache and projections. The native import is shared by the Keeper module graph and by the planner, whose `phase_finish.py:18` imports `events`. A broken extension can prevent those modules from importing before any read or write runs.

There are **54 production lock calls** in write-verb paths at the following base locations. Each remains in place. `store_create.py:347` is a docstring.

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

There are 23 direct test fold calls at the base, including one embedded in a Rust fixture. They are listed below. `rust/plangraph-cli/src/keeper_policy/refresh_preview/scope/tests/release.rs:251` and `rust/plangraph-cli/src/keeper_policy/refresh_preview/scope/tests/delivery.rs:189` mock the lock. The recovery handoff adds a separate Rust diagnostic calling both entry points in `rust/plangraph-cli/tests/keeper_events/contract.rs::false_close_reverted_legacy_store_contract`.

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

Use the existing PyO3 version and the existing connection adapter in `src/plangraph/keeper/db_pg.py::PgConnection`. Build through `host_sync_release/build.rs::with_artifacts` and publish through `host_sync_release/publication.rs::publish_release`. All three paths in `host_sync_release.rs::install_with` use `deploy_manifest/stamp.rs::ReleaseReceipt`. Verify the installed pair through `host_sync_release/readback.rs::readback`. Use the rollback journal in `host_sync_release/rollout_restore.rs::Snapshot`, both restart paths in `keeper_restart.rs::restart` and `keeper_deploy.rs::Deploy::run`, and the Python check environment in `fast_check_python.rs::resolve`. Hash chains, derived evidence comparisons, alias replay, token replay and criteria verification stay with their current owners. Use `pg-keeper-backup restore-test`'s restore tooling to prepare the isolated snapshot copy.

## Tests

1. `keeper_state_bindings_use_installed_extension` exercises both original Python entry points and all registry exports in a fresh target interpreter. `keeper_state_preflight_covers_package_targets` covers a Keeper and a non-Keeper package target, local and transferred artifacts, installed-release reuse, wrong ABI/digest, missing extension, and a failed probe with rollback and correct readback.
2. `keeper_fold_matches_python_snapshot_item_by_item` restores an authorized live-history snapshot copy in isolated PostgreSQL. With live connectivity disabled, export events once in sequence order. Run the pinned base Python fold and Rust on the same rows. Require equality of the ordered item keys, all fields, exact cached JSON text and evidence order, the unknown list, and the ordered `verify_integrity` problem list. Never sort these outputs for comparison. Record the revisions, snapshot digest, sequence range and counts. Keep the copied database, exported rows and mismatch payloads local to the isolated run.
3. `keeper_fold_differential_corpus` applies the same deterministic mutations to a snapshot sample and a synthetic corpus. Drop or null fields, exchange types, change truthy and falsey `released` values, reorder events and exercise malformed legacy payloads, bigints, floats including negative zero and exponents, NaN and lone surrogates. Compare result order and exact text or the exception's class and message, plus the unknown list even on exception. Generate the committed synthetic inputs and outputs from the pinned Python oracle before deleting its body. Store them with the oracle revision and a verified digest in `rust/plangraph-cli/tests/fixtures/keeper_state/fold_golden.json`. Use escaped JSON and tagged values or encoded inner literals where plain JSON cannot represent an input. The fixture has no production data and runs without the old Python fold or a snapshot.
4. `keeper_event_registry_matches_replay_and_exec_fence` checks the registry classification against every replay kind and exercises a state write through the owner ordering fence. Replace the source-AST checks in `tests/test_keeper_fold_unknown_type.py:129–155` and `tests/test_keeper_exec_ownership.py:52–71` after these Rust checks cover them. Preserve the remaining Python behavior tests and their registry imports.
5. `keeper_terminal_lock_matches_postgres` compares the application guard and PostgreSQL predicate on open, cancelled, review-passed, decision-closed and answered items and a done row without a terminal event. Verify driver errors and refusal messages, SQL guards on event, evidence, edge and item writes, and visibility of an uncommitted terminal event through the caller's connection. Re-run affected lifecycle regressions. Run the ignored recovery probe explicitly when the dependent item adds its event.

Risks include ordered replay and exception drift, caller transaction visibility, and an import failure across the fleet. The committed corpus, transaction fixtures and preflight matrix cover these failure modes.

## Non-goals

Keep existing keys, schemas, event semantics, HTTP shapes and authorization rules. Limit this item to porting the fold and the application lock. Recovery itself and writes to a live Keeper belong to separate work.

## Acceptance

The two Python bodies each contain one call line and the two migration reexports each contain one import line. Show each new Rust test fail on the base or on a planted divergence before it passes through the installed artifact. The offline snapshot comparison reports zero divergences item by item and foreground admin verify emits the same result as the base. The Rust guard and PostgreSQL fixtures agree on the terminal contract.

Estimate **1,500–1,900 changed lines, 28–40 engineering hours**. Budget roughly 330 lines for Python deletions and import bridges, 560 for the Rust fold, registry and guard, 390 for packaging and rollback, and 610 for tests, corpus and documentation.

## Design review r1

- Review r1 SOURCE (call sites): taken as verified. One admin fold call, 54 write-path guard calls and both mocks are recorded above.
- Review r1 PATH (live reads): taken. Fleet package preflight covers the imports, including the planner.
- Review r1 SOURCE (registry scope): taken. Rust owns and exports the three registries, with the Python compatibility imports in scope.
- Review r1 TEST (parity proof): taken. Differential inputs cover values and exceptions beyond the snapshot.
- Review r1 SOURCE (JSON fidelity): taken. The fold uses Python objects, truth testing and cached-text serialization.
- Review r1 TEST (order and oracle): taken. Ordered results are checked against a committed synthetic oracle and digest.
- Review r1 SCOPE (estimate and split): taken. Stage the artifact pipeline before the behavior cutover and budget both stages in this card.

Open for implementation verification: enumerate the package and interpreter matrix from the host-sync inventory and attach per-target results. Generate and pin the synthetic golden while the base Python oracle remains available.

Review r1 SCOPE (local permission rule): rejected as out of scope. `.claude/settings.local.json` is outside the tracked repository and both item write sets.
