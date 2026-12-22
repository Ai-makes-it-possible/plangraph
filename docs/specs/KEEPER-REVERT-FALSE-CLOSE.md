# KEEPER-REVERT-FALSE-CLOSE

- plan_source: Supplied Keeper brief for `plangraph:KEEPER-REVERT-FALSE-CLOSE`, D-7320, D-7337, the pipeline-plan-1095 decisions at 17:48 and 18:02 UTC, D-7344 and the first design review.
- base commit: `ccf0887f5691d1eb2b1a3271871dacdc8ebe7245`
- card SHA-256: `8e46b24ac0553e02ddaa99405de0ef9df210332b04ae18fee2a576c6a3c663cf`.
- tree SHA-256: `9287bb510dd8968a6e4875977d0f07456654e6bc5001384dc3269440d1272f2b`.
- evidence_after_deploy: Record the migration version, unchanged key, close sequence, restored lifecycle fields and decision reference. Exercise fixture PostgreSQL in this build. Live deployment and writes require separate authorization.

## Objective

Restore a falsely closed item to its pre-close lifecycle state under the same key, with one audited router reversal.

## Decision sources

D-7344 requires [plangraph:KEEPER-EVENT-FOLD-AND-TERMINAL-LOCK-IN-RUST](KEEPER-EVENT-FOLD-AND-TERMINAL-LOCK-IN-RUST.md). Both the Rust `EVENT_TYPES` and `STATE_EVENT_TYPES` must be in use before adding this event. Register `false_close_reverted` as known and state-writing in Rust so the Python compatibility exports and `store_exec.py::ExecMixin._exec_state_after_owner` see it without a Python edit.

Land `plangraph:IMPROVE-INVESTIGATION-RECORD` before opening this implementation. Its shared registry and protected migrate command supersede the proposed dedicated false-close restart step. The merge-lock predecessor owns the manifest and executor's first landing. This item owns the false-close SQL, rollback command mode and both migration and replay tests.

Ordering question for the plan owner when this item and `plangraph:ITEM-CATEGORY-RANKED` are both ready. Options are category first or false-close first. Default to category first. Give the shared manifest, SQL module and executor to one writer at a time. The second writer rebases on the first landing and takes the next contiguous version. If false-close lands first, a later registration must be rolled back before false-close can be rolled back.

`store_waiver.py::_auto_close_one` records an `evidence_added` event whose commit reference carries `source=merge-close`, landing proofs and the close head. Require that proof, the corresponding terminal `review_passed` with `released`, and one unambiguous close batch for the same key and actor. Use the existing per-item delivery classifier on every closing landing. Refuse an unknown, code-bearing, manually recorded or otherwise ineligible close. Use the authenticated router principal and the recorded-decision lookup and `D-[0-9]+` syntax check in `store_reopen.py:43–57`. Keep the close and evidence in the original history.

## State and ownership

- **Current lock.** `schema_pg_baseline.py::pgk_locked` locks on cancelled item rows or any historical `review_passed`, `closed_on_decision` or `answered`. Its ten trigger predicates cover event insert and evidence, outgoing-edge and item insert/update/delete. The separate append-only guards remain in force. `Store._assert_unlocked` mirrors the current rule and `store_reopen.py::ReopenMixin._reopen` requires `in_review`.
- **Effective terminal event.** The migrated rule locks a cancelled row or any same-key terminal event without a later admitted `false_close_reverted` whose numeric `close_seq` equals that event's sequence. A newer terminal event locks the key again. Use a single schema-qualified PostgreSQL predicate for the SQL triggers and the Rust application guard's lookup on the caller's connection. The Rust guard continues to preserve cancellation precedence and refusal text. Use partial terminal and reversal indexes. Restrict the reversal index to this event kind and key the match by item key and target close sequence extracted from validated text payload. Each check is bounded by terminal events for one key with an indexed match per candidate, plus the item lookup by key. Ordinary events never enter the payload parser. Measure fixture query plans for many unrelated events and repeated closes on one key.
- **Authorization.** The migration installs a schema-qualified, fixed-search-path `SECURITY DEFINER` recovery function whose dedicated no-login owner has only the required write grants. Grant execution only to a separately configured recovery login used after router authentication. Revoke execution from PUBLIC and the ordinary Keeper writer. The recovery login has no direct write grants or membership in the owner role, and the ordinary writer cannot impersonate either role or alter the function, triggers or protected tables. Validate these grants before enabling the route. The trigger runs for every `false_close_reverted` insert, including on an unlocked key. It requires the privileged recovery-function context, router attribution, a well-formed decision reference, `cause=spec_only_landing` and a target sequence that is the sole in-force, eligible automatic `review_passed` for the same done row. Require a JSON integer close sequence and enforce the same prerequisites when the key is unlocked. Payload role text and caller-controlled session settings confer no authority. Validate recorded-decision existence and all landing proofs in the authenticated Rust route, then revalidate persisted witnesses in the transaction before writing.
- **Restore point.** Hold the existing schema writer lock and recheck the terminal sequence before replay. Use the contiguous, identifiable automatic-close batch ending at that sequence. `store_waiver.py::_auto_close_one` can emit deploy evidence and a pending-probe note before `_land_merged`. That function can add review backfill, clear exec ownership and synthesize `submitted` before commit evidence and `store_review.py::_pass`. A prefix ending just before `review_passed` can therefore already describe `in_review`. Derive the restore point from the prefix before the entire proven close batch. Check the exact evidence reference, event order, actor, timestamps and allowed sequence of events from the existing close path. If the historical rows do not distinguish a unique batch boundary, refuse with `ambiguous_close_history`. Do not infer prior state from a same-second neighbor or from caller input.
- **Restore payload.** Carry a typed `restored` record with `state`, `epoch`, `round`, `claimed_by`, `delegate`, `reviewer`, `lease_until` and `review_waiver`, plus `close_seq`, the prefix boundary, decision reference and cause. This follows the explicit replay contract of `events.py:249–259` for `item_reopened`. Compare the supplied restore record to the Rust prefix fold before committing. This uses the reconstructable lease from history, with its original deadline rather than extending it. Retain unrelated cache metadata and immutable evidence and token history. Keep any exec retirement recorded by `store_exec.py::_exec_clear`; recovery does not revive retired exec owners or revoked authority.
- **Atomic write.** Under that same writer transaction, append the authorized reversal with its event hash and audience, then apply the identical restored fields to the one affected item and record the audit row. The later update in the same transaction sees the inserted reversal and its now-effective lock state. Reject a concurrent close, changed witness, failed guard or second reversal and roll back the entire transaction. The original terminal event remains independently verifiable.
- **Migration and down.** Append the next contiguous version to `configuration/keeper-native-migrations.toml`. Declare the false-close SQL module under `rust/plangraph-cli/src/keeper_policy/native_migrations.rs` and dispatch its up and down steps through `rust/plangraph-cli/src/keeper_merge_lock/migration.rs`. The existing protected `keeper-policy migrate-native` invocation applies the up step before restart. Up replaces the function and insert trigger and records its version in the shared ledger under the migration lock. The second run is a no-op. Down requires the exact false-close version at the installed ledger tail and takes the same migration lock and schema writer fence before checking reversal history. Refuse if any reversal event exists, including after a later re-close. In that case keep both the Rust fold that understands the event and the migrated lock in service. With no reversal history, down restores the exact prior function and trigger, removes the recovery objects and reversible grants, and removes only this step's ledger row in that transaction. The rollback artifact pair may then return to the prior fold and lock together.

## Call paths

Dispatch the recovery command alongside `rust/plangraph-cli/src/site/keeper_as/router_write.rs::evidence`, sharing `site/keeper_as.rs::profile_env` and the `SlowKeeper` transport. In `rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon.rs::serve`, call the Rust installer in `python/revert_close.rs` before `src/plangraph/keeper/daemon.py::run`. Preflight the name, then add `revert_false_close` to the live `api._WRITE_VERBS` set and `api.ROUTER_VERBS` mapping together. Refuse startup on a collision or failed binding. Use the existing `(store, principal, body, need)` callback contract through `api.py::KeeperHandler::_request_write`. The stock handler owns method checks and authentication. The Rust callback checks router identity and project scope before entering the restricted database recovery transaction. Keep all Python files unchanged.

Add the explicit rollback invocation `plangraph keeper-policy migrate-native --config CONFIG --dsn-file FILE --rollback-false-close VERSION`. Update the dispatch and help in `rust/plangraph-cli/src/keeper_policy.rs::run` and extend the investigation prerequisite's `rust/plangraph-cli/src/keeper_policy/native_migrations/command.rs` parser and dispatcher. `VERSION` selects the applied false-close version. The flag takes a positive integer, is mutually exclusive with `--dry-run`, and can call only the false-close down step. Reuse the configured schema, private owner-DSN validation and migration connection from the up command. The rollback branch validates the existing baseline and ledger under lock without applying pending up steps. It reports nonzero on refusal without DDL or a ledger change. Normal restart supplies no rollback flag. The compatibility lock-migration alias does not accept it.

In the protected landing runbook, require separate live approval. Use the verified installed migration binary with the protected unit's config, owner DSN and administrator environment. Verify the prior artifact expects the preceding ledger version and quiesce Keeper writers before running down. After success, verify the preceding version with the prior artifact's `check-native-schema` using the runtime role, then start the prior service and record the version. On refusal keep the current artifact and schema pair. The rollback command does not restart a service or select an artifact.

The following are accepted historical-reporting residuals for the build. The normal item state and mutation guard reflect the recovery. The legacy fields below still report what the historical close recorded. They do not establish current terminal state.

| Reader | Behavior after recovery |
| --- | --- |
| `store_read.py:152–163` and `248–257` | Show and snapshot still expose the historical `done_at` and `reviewed` fields. Verified evidence remains visible, so `merged` can also be true. Snapshot date filters that use `done_at` can still select the item. |
| `store_read.py:431` | The seven-day distinct close count can include a reverted close. Project state counts and recent done rows use the current item state. |
| `store_needs.py:150` | An answer view with an answer row can still attach the historical completion timestamp. |
| `anchor.py:33,276–281` | The historical close still qualifies for a done anchor. The reversal is covered by a subsequent chain head, with normal periodic anchoring. |
| `changelog.py:26,63,95` | The historical close remains visible as a close entry. The existing changelog does not add a reversal entry or decision reference. Raw scoped events retain the audited reversal. |

Call this distinction out in the router operation's documentation. Before any live recovery, the operator must account for consumers interpreting these historical fields as current. Changes to these legacy projections require separate authorization or a follow-up Rust port.

Update the mapped Keeper operations, PostgreSQL, landing-train, Keeper overview and site configuration docs with the implementation. Use the landed source coverage from the migration and state-fold prerequisites, including the state crate sources and migration command module. Add the single canonical per-source `docs-map.d/<fragment>.map` rule in the tree for the new false-close SQL module. Keep its mapped operations guidance in the same change.

The exact `write_set` confines implementation changes. Keep the frozen Keeper Python sources as read inputs. `rust/worker-core/src/confine.rs::evaluate` refuses changes outside the write set, and `src/plangraph/planner/context_pack.py::_collect` also applies `forbid_paths` to read inputs. Use the 1m context window to fit the rollback and recovery paths together.

## Reuse

Reuse `keeper_policy/refresh_preview/python/delivery/classify.rs::classify` and its per-item attribution, shared with `delivery.rs::Python::warm_delivery_classes`. The automatic close gate in `delivery.rs::delivery_proofs` filters out spec-only proofs, so recovery uses the recorded proofs as classifier inputs. Reuse the recorded-decision resolver, the protected restart migration credentials, the schema writer lock in `db_pg.py::PgConnection._control` and the canonical event/hash and audience contract in `events.py::append_event` and `store_support.py::SupportMixin._append`. Use the Rust fold and registry from the prerequisite and a single PostgreSQL predicate for the application and DB guards. Document the command beside the landing-classification rules in `docs/keeper-operations.md#scheduled-keeper-merge-close` and register it in `capabilities.toml` beside the existing router evidence command.

## Tests

| Test ID | File | File status |
| --- | --- | --- |
| `false_close_revert_restores_pre_close_fold` | `rust/plangraph-cli/tests/keeper_events/contract.rs` | changed |
| `false_close_revert_rejects_unauthorized_insert` | `rust/plangraph-cli/tests/keeper_events/contract.rs` | changed |
| `false_close_revert_reclose_locks_again` | `rust/plangraph-cli/tests/keeper_events/contract.rs` | changed |
| `false_close_migration_up_down_preserve_history` | `rust/plangraph-cli/tests/keeper_events/contract.rs` | changed |
| `false_close_revert_legacy_read_residuals` | `rust/plangraph-cli/tests/keeper_events/contract.rs` | changed |
| `false_close_reverted_legacy_store_contract` | `rust/plangraph-cli/tests/keeper_events/contract.rs` | changed |

1. `false_close_revert_restores_pre_close_fold` exercises the authorized route and actual automatic close shapes from `open`, `claimed` and `in_review`. Check exact persisted restored fields, `verify_integrity() == []` and the event chain. Keep historical evidence and retirements. Include deployment evidence or a synthetic submit before the terminal event and reject an ambiguous older history without changing the item.
2. `false_close_revert_rejects_unauthorized_insert` refuses a missing, malformed and unrecorded decision, non-router principal, true code close, forged router-role insert by the ordinary database writer, wrong key or sequence, and an execution attempt by a database role without recovery grants. Ordinary terminal event and item edits stay refused. A scratch test exercises both the authenticated route and direct DB permissions as their separate principals. Exercise the installed daemon over HTTP and verify unknown route 404, GET on the recovery route 405 and authenticated non-router refusal 403. Check that each refusal leaves the event log unchanged.
3. `false_close_revert_reclose_locks_again` checks repeat refusal with no new mutation or reversal, then a subsequent legitimate close and both lock boundaries. An attempt to reverse the old close after re-close is refused.
4. `false_close_migration_up_down_preserve_history` drives the installed `keeper-policy migrate-native` CLI twice on up and checks exactly one false-close entry after the predecessor ledger rows. Invoke `--rollback-false-close VERSION` and compare prior SQL definitions and the remaining ledger after success on an empty reversal history. Verify refusal for missing or unsafe migration DSN files, invalid or non-tail versions, the `--dry-run` combination, and any audited reversal. Each refused invocation leaves both ledger and schema intact.
5. `false_close_revert_legacy_read_residuals` checks show/snapshot current state alongside historical fields and date selection, the digest close count, the answer timestamp, done anchoring, changelog history and the raw event's decision. Fixture scope only.
6. This recovery item adds `false_close_reverted_legacy_store_contract` to the existing `rust/plangraph-cli/tests/keeper_events/contract.rs`. Use the legacy replay and mutation guard as the negative control, then exercise the structured restored payload and migrated PostgreSQL predicate through the same entry points. Keep the PostgreSQL diagnostic opt-in with `#[ignore]`. The exact acceptance invocation below must run one test against the disposable schema and fail if the fixture is unavailable.

## Non-goals

Keep all 42 keys in place. Preserve append-only history. Build and test against scratch PostgreSQL. The frozen Python projections above keep their historical meanings.

## Acceptance

```sh
cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test keeper_events
cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test keeper_events contract::false_close_reverted_legacy_store_contract -- --ignored --exact
```

## Design review r1

- Review r1 SCOPE (frozen Python): taken. The known-kind and state-ordering registry changes are Rust edits and depend on the completed port.
- Review r1 SCOPE (tree gap): taken. The Rust binding, replay and guard paths now carry budgets.
- Review r1 PATH (read paths): taken. The historical reporting residuals have explicit fixture coverage and a live-use limitation.
- Review r1 STATE (lock predicate): taken. Match the in-force close by key and sequence, share the predicate, budget the query and check re-close.
- Review r1 STATE (trigger authority): taken. The recovery-only database role and restricted function provide authority beyond event fields.
- Review r1 STATE (pre-close restore): taken. The typed restore record is checked against the pre-batch fold and tested for all three source states.
- Review r1 STATE (down): taken. Down refuses once a reversal exists and the compatible fold/schema pair stays installed.
- Review r1 TEST (retained conditions): taken. Router authority, decision, terminal refusals, original history, repeat and migration tests stay in the contract.

Open for implementation verification: check the historical close shape and role grants on an isolated fixture and report unprovable close boundaries. The route must refuse those items and remain disabled on an incompatible installation.
