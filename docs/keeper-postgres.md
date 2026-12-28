# Keeper on Postgres (RT-P1-KEEPER-PG-CODE, W1)

The keeper uses PostgreSQL. The contract, storage, and migration tests exercise
that backend, with its own PostgreSQL service in CI.
The Rust storage-schema fixture can also use the test runner's disposable
PostgreSQL cluster for a local run.
The same target runs the native Keeper batch graph against a fresh schema per
fixture in the `postgres-fixtures` CI job. A pull request selects that job when
it changes the batch graph, its daemon hook installer, or the storage-schema
integration test program and its batch and storage modules. The runner lists
batch graph and snapshot acceptance cases as ignored when the authorized test
DSN is absent.
The same test program checks the committed examples: a pull request that changes
a file `tools/split/build_examples.py` reads runs the PostgreSQL suite, and that
run fails when the examples are stale.

## Selecting the backend

* Existing configurations can keep `"backend": "postgres"`. PostgreSQL is
  also the default when the backend setting is absent.
* Set the DSN in `keeper.json` or in `PG_DSN`. The client keeps the DSN out of logs.
* Set the namespace with `pg_schema` or `PG_SCHEMA`. Otherwise the schema name
  derives from the configured `db` path. That path anchors local files such as
  the keeper liveness marker and gives test keepers distinct schemas.

## Rehearse a history rewrite

Set `PG_DSN` for a local Keeper database connection and pass the existing schema
and Keeper project explicitly. This command previews a filter-repo map.

```sh
plangraph keeper commit-remap load --schema keeper --project demo --map .git/filter-repo/commit-map
```

The JSON report includes the SHA-256 of the original map bytes, the number of
recorded commit evidence rows that resolve, and the distinct unmapped or removed
SHAs. Add `--apply` to record every pair and the source digest in that Keeper
schema. The import is transactional and can be repeated with the same map.
Evidence rows keep their original references.

`plangraph keeper commit-remap resolve --schema keeper --project demo SHA`
reads back an alias. Use `after-main --schema keeper --project demo --repo DIR SHA MAIN_SHA`
in place of `resolve` to verify ancestry against a pinned main commit.
The Keeper service also reads the map for a refused `commit+ci` evidence row, see
[commit ids after a history rewrite](keeper/merged-close.md#commit-ids-after-a-history-rewrite).
The other readers of commit ids listed there do not, so keep production history
intact until you have checked them.

## Seam

`src/plangraph/keeper/db.py` stays the only way the keeper opens a database. `open_db(path, create=, backend=, dsn=, schema=)`
returns a `db_pg.PgConnection`. The adapter accepts the store’s portable SQL with `?` placeholders and returns rows addressable by index and by name.
The adapter translates store SQL and exposes PostgreSQL errors and rows to its callers.

| Difference | Handling |
|---|---|
| `?` placeholders | translated to `%s` by the adapter (quoted literals skipped) |
| `BEGIN IMMEDIATE` | adapter: `BEGIN` + transaction-scoped advisory lock (see Locking) |
| `cursor.lastrowid` | `events.seq` is assigned by the append (last seq + 1, no sequence); `run_tokens.id` via `INSERT ... RETURNING` |
| exceptions | `db_errors` groups PostgreSQL driver and keeper adapter exceptions |
| rows | `PgRow` supports lookup by index or name, `keys()` and iteration over values |
| `bool` parameters | converted to `0/1` for integer columns |
| text ordering | text keys use `COLLATE "C"` for deterministic ordering |
| JSON columns | `TEXT` holds canonical JSON for event hashes |
| triggers | plpgsql functions + row triggers, same names and same `key is locked` / append-only messages, `ERRCODE 23000` |
| authorizer (DDL deny) | adapter statement guard refuses DDL on a keeper connection; real enforcement is a runtime DB role without DDL rights |
| `lock_keeper` flock | session advisory lock on a dedicated connection with TCP keepalives (one writer across hosts; pre-boot same-host holder terminated once on lock refusal) |

## Locking

PostgreSQL writes use `BEGIN` followed by `pg_advisory_xact_lock(<const>, hashtext(schema))` to serialize writers within a
keeper schema at `READ COMMITTED` isolation. The store re-reads and checks state, epoch and lease inside the transaction,
so concurrent claims have one winner. The default lock timeout is 5 seconds and expiry maps to a `conflict` refusal.

Background Jev observers open a separate connection to the same PostgreSQL schema using the caller's live connection settings.
The Keeper adapter sets `jit = off` with the session lock timeout. PostgreSQL
can otherwise compile an expensive estimated plan even when the read returns
only one row.

## Schema and migrations

Migration 7 adds the five exec ownership columns. Migration 8 adds the scoped oversight token and append-only op audit tables.

`schema_pg.py` holds a versioned migration list. Version 1 creates the baseline tables, indexes and locking triggers.
`schema_migrations(version, name, applied_at)` records each application. `open_db(create=True)` and `pg admin migrate`
apply pending migrations under an advisory lock. A runtime connection opened with `create=False` requires the current schema.
Add new migrations after the shipped registry entries. The storage test checks the installed bus, metrics, oversight and projector catalogs.

Migration 16 creates `event_audience` for the scoped replay feed. Run
`pg --config CONFIG admin migrate` with the migration role before restarting
the keeper. The runtime role needs SELECT and INSERT on `event_audience`.
The pre-audience database test checks PostgreSQL `pg_constraint` before and after the upgrade. The catalog checks confirm
that `events.type` is text with no CHECK. The test then appends and replays
all four new grant and question kinds. `EVENT_TYPES` is the application
fold vocabulary.

Migration 18 installs `landing_stages` with `pg admin migrate` using the schema
owner's connection. Each completed stage
has a repository, batch key, name, positive attempt number, exact Git head, and
start and end times in UTC Unix milliseconds. Producers use
`landing_stage_insert.sql` with the same identity on delivery retry. The first
record wins. A new execution of that stage uses a new attempt number. The read
query in `landing_stage_list.sql` returns the batch's stages in start-time order.

Migration 28 widens the landing stage check to accept the nine batch step kinds.
Existing stage names, retry keys, heads
and timestamps are preserved. Run the normal Postgres migration before updating
a producer that journals the new names.

Migration 19 installs the keeper landing journal. A configured lander writes the
train's frozen manifest, landing mode and receipt inputs before a PR merge or tested fast-forward.
`merge_batch.py settle` discovers unfinished trains and verifies the landed commit
against main. For tested fast-forward, the exact tested head must be an ancestor
of main. Settlement records the checked PR outcomes before advancing the cursor
and excludes moved PRs from cleanup. Recovery uses the keeper merge lease for that repo.
A new push can replace the prepared manifest while the train is open.
Set `PG_LANDING_HOSTS` to the host registry for the three repository checkouts.
Each host entry supplies `PG_LANDING_BUILD_STAMP` and, for repair,
`PG_LANDING_SYNC_EXECUTABLE` as absolute paths. The executable receives the
repository root and merged SHA. The stamp names the build head and installed
binary paths with SHA-256 digests. Each entry also sets `PATH` to the push
worker's effective PATH (absolute directories only); the agent resolves
`plangraph` on that PATH, never on its own, and refuses a stamp without the
train CLI, a missing or relative PATH, or a `plangraph` whose bytes differ from
the stamp (a shadow copy earlier on the PATH is named). A host without `PATH`
is refused before its agent runs. Settlement persists all three receipts
before advancing past host verification.
To stop landed native writers during host verification, set
`PG_LANDING_WRITER_RECORDS` in each host entry to an owner-local JSON array of
candidate record paths. `pg-spawnd writer-stop MERGED_SHA RECORD...` reports
which candidates it stopped or kept. `pg-spawnd writer-resume RECORD` resumes
the preserved session from its original request and worktree.

Migration 20 stores individual GitHub Actions job timings. The lander imports the
exact run and attempt with `plangraph landing ci-import OWNER/REPO BATCH HEAD RUN ATTEMPT`.
The writer and delta reviewer use `PG_LANDING_REPO` for the repository identity.
Train push, GO observation, merge and host sync share the train's keeper batch key.
Use `plangraph landing report OWNER/REPO BATCH` for the train card and milestone
timestamps, or `plangraph landing report OWNER/REPO --day YYYY-MM-DD` for the slowest
stage completed that UTC day. The GO request includes the elapsed stage summary.
Import the green main Actions attempt under the same batch key to populate
the exact merged-head completion and the elapsed time from the folded parts' ACCEPT.

Migration 21 records dependency claims against accepted open-train heads. The landing fixture upgrades a schema built through
migration 20 and checks that existing principals can claim against accepted heads and release claims when a train is dropped.
Migration 22 indexes
keeper incident events by item and sequence. Migration 23 records card effort decisions, and
migration 24 stores terminal spawn attempt outcomes. Migration 25 adds the claim definition event index.

For a batch that advances the keeper schema, copy the GO request's standalone
`MIGRATION <version>` field into the GO decision for the exact batch head.
Native migration checks that this decision is still active, including withdrawals that list several decision IDs.
With the Keeper decision source, the GO must have been recorded by a router principal.
The landing commands (`tools/merge_batch.py land`, `pg go-row check`, `land-train go-verify`, `land-train finish`) and `ci-gate` (`land-train require-migration`) enforce or emit that field on the exact head.
The Rust schema-gate fixtures use the same frozen `Migration` dataclass and tuple as
the runtime registry. The CLI test checks that both readers report the same version.
Native migration 31 adds the append-only decision ledger. Its import receipts
record the full base and the highest sequence verified against the protected log.
Native migration 32 adds the singleton table `keeper_snapshot_read_revision`.
`keeper_bump_snapshot_deployment` on `keeper_deployment` and
`keeper_bump_snapshot_deployed_edges` on `keeper_deployed_edges` advance its revision
after insert, update, delete or truncate statements. On `landing_trains`,
`keeper_bump_snapshot_train_insert`, `keeper_bump_snapshot_train_update`,
`keeper_bump_snapshot_train_delete` and `keeper_bump_snapshot_train_truncate`
advance it when a train enters or leaves the open set or its ready inputs change.
The triggers use `keeper_advance_snapshot_read_revision`, a security-definer
function with public execution revoked. The migration grants the runtime role
only `SELECT` on the revision table and adds no right on any other table.
Before migration 32, ready and show use their direct reads. Snapshot generation
still checks deployment rows on schemas 30 and 31.
Protected deployment applies
all pending native migrations in one transaction. The minimum startup version remains
30 with the default source. See [switch the decision source](decision-record.md#switch-the-decision-source).

For the merged-unit restart, the access owner provisions a regular file owned by
the deploy user with mode `0600`. It holds the migration role's DSN for the same
database as the keeper configuration. The role needs schema ownership or its
equivalent DDL and migration-table permissions. Creating a missing schema still
requires database-level permission.

The file accepts a raw PostgreSQL DSN or one `PG_DSN=<value>` line. The value
can be wrapped in matching single or double quotes.

On the keeper host, point the effective unit at the candidate checkout and use
its runtime configuration:

    plangraph keeper-restart CHECKOUT KEEPER_CONFIG MIGRATION_DSN_FILE

The command reloads the user systemd manager before reading the unit. It checks
the unit's working directory and expects a direct Python `-m plangraph.keeper.daemon
--config PATH` command. The admin commands use that interpreter and the user
manager's environment, including the unit's `Environment`, `EnvironmentFile`
and `UnsetEnvironment` settings.

The command runs `pg admin migrate --dsn-file FILE --dry-run` to validate the
file without connecting. It then runs the migration and opens
the candidate schema with the runtime role through `pg admin check-schema`.
It requests the restart only after all checks and the migration succeed. A reload, migration
or runtime schema-check failure leaves the existing keeper process running.

A query that reads a field of an event's JSON text excludes rows with an escaped NUL
before the cast, because PostgreSQL refuses such text as a whole. The order is fixed by
a `CASE`, as in `feeder_backoff/attempt_filter.rs`; two conditions joined by `AND` do
not fix it. The guard matches the text, so the writers of the matched fields refuse
a backslash in them.

## Hash chain

The keeper hashes canonical JSON (sorted keys, no whitespace, ASCII) over
text values. The PostgreSQL replay tests pin the historical event hashes.
The HTTP tests recompute the expected head after each write. PostgreSQL
triggers reject event mutations, and `pg admin verify` checks the stored chain
and cache integrity.

## CI

The PostgreSQL service job runs the contract and keeper storage tests, plus
integration fixtures that use a real keeper database. The general Python
shards exclude the keeper set. PostgreSQL skips are recorded by individual
pytest node ID with a reason in `tests/keeper-postgres-skips.json`.

## W2: design-3 tables, states, store verbs

PostgreSQL migration 2 installs design-3 tables and their guards. Text-valued
lists use canonical JSON. The keeper assigns attempt and question IDs under
the write lock.

| Table | Columns / rules |
|---|---|
| `cards` | `key` PK -> `items.key`; `outcome`, `read_set`, `write_set`, `exports`, `forbid_paths`, `check_cmd`, `check_kind` (`change`/`regression`, default `change`), `check_reads` (JSON list, default `[]`), `smoke_checks`, `heldout_check`, `window_class` (`128k`/`256k`/`1m`), `risk_tags` (JSON), `estimate_tokens`, `updated_at`. Mutable (full replace). |
| `attempts` | `id`, `key`, `n`, `harness`, `model`, `combo`, `class`, `started_at`, `ended_at`, `exit_class` (design 4.5: ok, check_fail, no_change, flaky_check, usage_limit, outage, lease_lost, worker_crash, stall, timeout, rebase_conflict, merge_refused, probe_fail, contract_defect, needs_input, cancelled), `tokens_in`, `tokens_out`, `cost`, `run_id`, `workflow_id`, `log_ref`; `UNIQUE(key, n)`. Append-only (a finished attempt is recorded once). |
| `decisions` | `id` (e.g. `D-1285`), `ts`, `actor`, `kind` (`operator`/`judge`), `text`, `closes`, `waives` (JSON key lists). Append-only. |
| `questions` / `answers` | question: `id`, `key`, `text`, `default_answer`, `deadline`, `risk_tags`, `state` (`open`/`answered`/`timeout`), `created_at`. Answer: `question_id` PK, `ts`, `actor`, `text`, `source` (`answer`/`question_timeout`). `answers` append-only. |
| `budget` | PK `(provider, day)`; `tokens`, `cost`, `meter` (the Claude weekly meter). Upsert of absolute values. |

States: `schema.STATES` = open, ready, claimed, in_review, done, cancelled, running, needs_input, waiting, failed, parked
(`views.STATES` is the same tuple, so `validate` accepts them). `set_state` moves an item among the non-claim states
(open, ready, running, needs_input, waiting, failed, parked); claim, review, done and cancel keep their own verbs, a claimed
or locked item is refused, setting the current state is a no-op without an event. `cancel` now also accepts an item in any
live state (it was open/claimed/in_review).

Events: one new kind `state_set` (`{state, was, reason}`), folded in `events.fold` (state only; `verify_integrity` covers it).
Existing kinds, payloads and hashing are untouched; `test_keeper_pg_parity.py` pins the head of the pre-W2 replay.
The other new tables carry no events (their append-only triggers are the tamper guard; the audit log records every verb).

Store verbs (`store_cards.CardsMixin`, no new HTTP routes): `put_card`, `get_card`, `record_attempt`, `add_decision`,
`ask_question`, `answer_question`, `set_budget`, `set_state`. Roles: cards, attempts and states by router, system or the l1 of
the item's project; decisions and answers by router only; budget by router or system; questions by router, system or a
l1/worker/spawner of the item's project. Questions follow design 4.8: a question with a default needs a deadline;
`source='question_timeout'` (router or system) applies the stored default once the deadline has passed; a question tagged
auth, secrets, money, live-step or public-release cannot carry a default and never times out.

## Legacy cutover

The SQLite-to-PostgreSQL copy command retired under D-7209. The
[cutover record](plan/rethink/keeper-pg-cutover.md) describes the one-time
migration. Use the [keeper backup procedure](keeper-backup.md) for the live
PostgreSQL schema.

## Keeper planning baseline

Install the `pg-telemetry` binary alongside `plangraph`, then run
`plangraph baseline --keeper-only [--since RFC3339]` on the keeper host.
Set `PG_TELEMETRY_DSN_FILE` to the private reader DSN file and `PG_SCHEMA`
to the keeper schema if it differs from `keeper`. The reader needs SELECT
on the report columns of items, edges and events. The reports share one
repeatable-read, read-only transaction and a single timestamp. The optional
window applies to event counts. Readiness and fanout use the full graph.
Both ready lists sort by inherited priority, then by direct unblock count,
estimate and item key. The tie and lower-priority dependency gauges use the
stored priority.

The same report includes `weekly_seats_missing` for the last complete
Monday-to-Monday UTC week, independent of `--since`. It counts
`review_passed` events and how many carry the `seats_missing` flag. A
reopened item that passes review again contributes another close event.
The share is null for an empty week, unreadable close flags in that week,
or review closes with unreadable timestamps. The report counts those
timestamps separately because the closes could belong to the reporting
week. The metric measures flags recorded in the same event snapshot as the
baseline counts.

The PostgreSQL fixture runs with
`cargo test -p pg-telemetry --test postgres -- --ignored` from `rust`.
The default run of the `postgres` target checks that malformed reader connection
strings receive a generic error. That check needs no database.
Set `PG_TELEMETRY_TEST_DSN` to a disposable PostgreSQL database for fixture
setup. Each run creates its own schema and restricted reader role before running
the report, so parallel runs on the same server can clean up independently.

Native PostgreSQL schema tests cover locked-row upserts, runtime DDL denial, advisory lock contention in a disposable schema, and placement ledger column types and nullability.

The PostgreSQL storage test target also runs the snapshot cache daemon
acceptance tests. Those tests use a private schema and print a named skip
when the PostgreSQL fixture DSN is absent.

The PostgreSQL storage contract checks that the retired administrative
scaffolding table is absent.

The Rust fixture checks interpreter and database availability before running
schema and locking cases. An explicitly authorized test DSN requires the
interpreter's PostgreSQL client dependency.

### Native deployment schema

Migration 30 adds the deployment projection and audit tables and the explicit
deployed-edge overlay. It backfills old done rows as deploy unknown. Previous
Keeper releases continue reading the legacy lifecycle and event tables.

Run the rehearsal against the authorized copy with
`plangraph keeper-restart --deployment-state --dry-run --close-keys FILE
--backup-dsn-file BACKUP_DSN_FILE CHECKOUT KEEPER_CONFIG MIGRATION_DSN_FILE`.
The keys file contains `keys`, `apply: false` and the recorded `decision`.
Before reporting readiness, the rehearsal makes a backup, verifies an isolated
restore and removes the temporary backup directory. Review the migration counts,
readiness timings and exact named preview before applying the migration.

Both modes require `--backup-dsn-file`. Both DSN files must be regular files
owned by the caller with mode 0600. They name the same PostgreSQL host, port
and database. The backup login needs read access for the dump and the existing
ability to create the isolated restore database.

For installation, quiesce Keeper traffic and stop the Keeper service. Point its
effective unit at the candidate checkout and configuration. Keep the
merge-close hold present and both timers disabled. Provide the unit's runtime
connection settings and interpreter in the restart environment, plus the
separate DDL DSN file.

```text
plangraph keeper-restart --deployment-state --apply --go DECISION PR REPOSITORY HEAD --backup-dir DIR --backup-dsn-file BACKUP_DSN_FILE CHECKOUT KEEPER_CONFIG MIGRATION_DSN_FILE
```

The migration checks the protected GO and validates the backup login before
changing the schema. It verifies a fresh archive by restoring it to an isolated
database and checks the archive's event sequence against the quiesced Keeper.
Both modes report the redacted backup-tool error if backup or restore fails.
Apply commits the schema before requesting the native start and allows up to
180 seconds for startup verification.
The shipped Keeper unit accepts the preceding schema during rollout. A follow-up
pull request will require the new schema in the unit after the live migration.
Retain the backup receipt and the preceding binary and unit. A startup failure
reports the committed schema change and the failed step. Restore the verified
archive, binary and unit under
the recovery procedure before restoring traffic. Once the candidate accepts
writes, use a protected recovery plan that accounts for the intervening
events. See [Keeper backup and restore verification](keeper-backup.md).

The rehearsal reports the median default ready call on the original graph
before and after binding the native read path. It also times both unbounded
ready reads used to compute the dependency-ready delta and reports the
10 percent comparison when the fixture contains 6000 items.
