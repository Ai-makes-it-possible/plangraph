# RT-P2-DECISIONS

- plan_source. `plangraph:RT-P2-DECISIONS`, first slice of `plangraph:DATA-REPO-INTO-KEEPER` (owner decision D-4660; owner question of 2026-12-26 why the data repository still gets pushes). SHA-256 3719a649f71f5fb836312becf3582ae10b87b81cf634a8682c878c9839631ac8 (item text of the Keeper on 2026-12-26).
- base commit. fb3faf96d47ce97fbaba94ab6430f80ee9f10b7a
- card SHA-256. 32b8fc1c1c0fe92e148b0455f3a989f7f4986e79b75e8d4c47d100d0b7b5fb79
- tree SHA-256. b1991ce5830228b8e20c7b9f2cfea170f9d938c3be2d8fcda3ca662c64c206d7
- evidence_after_deploy. The live import with its SHA-256 equal to the log at the switch, one recorded row and one GO row with their ids, and 24 hours without a commit for a decision on `main` of the data repository.

## Dispatch prerequisites

- Held at dispatch false
- Item plangraph:Q-CTX-DROWS

## Objective

Decision rows are written into the Keeper database and no longer into `router/docs/decisions-log.md` of the data repository. In the seven days before 2026-12-26, 394 of the 397 file changes on that repository's `main` were this one file (7497 rows, 8.5 MB). After the switch the repository gets no push for a decision; the document stays readable as an export of the table, byte for byte.

One pull request, three commits, one per slice. Everything is inert until the configuration says `"decision_source": "keeper"`; the default is `"log"`. The live switch is not part of the pull request.

- S1. The table, the import, the export and the routes.
- S2. The Keeper and the landing commands read the document from the table when the source is `keeper`.
- S3. `plangraph decision record` and the GO rows of the landing commands are written through the Keeper when the source is `keeper`.

## Decision sources

- Fact: nothing is imported today. The field `decision_text` of a snapshot is read from the log by Git at request time (`src/plangraph/keeper/evidence_decisions.py::DecisionsAdapter`). The table `decisions` (`src/plangraph/keeper/schema_pg.py`) and its verb `add_decision` have no caller and stay untouched.
- Decided: the row keeps its text form `| D-N | project | cells |`. All readers parse text, column counts differ between old rows, and one stored line per row keeps every parser and every digest of a row as it is.
- Decided: the index (item DECISIONS-INDEX) is no prerequisite. It becomes a query on this table and gets no second store.
- Decided: `router/DECISIONS.md` (the rules) is not touched here; RIN-LEDGER-ARCHIVE-FLIP makes it an export.

### S1, schema

- Decided: `keeper_deployment_schema.rs` stays the one file of native migrations. The new migration has the next free number when it is written: 31, or one more for each migration that landed before it (PLAN-CLAIM-GATE and FEEDER-ONE-PLANNER-PREPARES-BATCHES-HOSTS-TAKE-THEM plan one each). This text calls it N. The SQL of version 30 stays unchanged. `INSTALL` becomes the ordered list `INSTALLS: &[(u32, name, sql)]`, and `deployment/admin.rs::migrate` applies every missing entry in its one transaction, from 29 or from any later entry, each with its row in `schema_migrations` and its grants. Any other start version is refused as today.
- Decided: `VERSION` stays 30 and means the version a Keeper needs to start. A new constant `LATEST = N` is the version `migrate` installs, the number the GO must declare (`MIGRATION N`), the number in the rehearsal report and in `restart_command`. `keeper_schema::at`, `keeper_deploy.rs` and `host_sync_release/rollout_preflight.rs` read the line `VERSION` and therefore see no change, also in the binaries that are installed today: the merge neither holds the release nor refuses a restart. `oversight/checks/keeper.rs` accepts every published version from `VERSION` to `LATEST`.
- Decided: a Keeper with the source `log` starts at 30 or above. A Keeper with the source `keeper` refuses to start while the tables of N are missing. So the merge forces no migration.
- Decided: migration N creates
  - `decision_imports(id BIGINT identity primary key, commit_sha TEXT, blob_sha256 TEXT, line_count BIGINT, next_id BIGINT, imported_by TEXT, imported_at TIMESTAMPTZ)`,
  - `decision_import_lines(import_id BIGINT, line_no BIGINT, line TEXT, primary key(import_id, line_no))`,
  - `decision_import_parts(blob_sha256 TEXT, part INT, parts INT, content TEXT, primary key(blob_sha256, part))`,
  - `decision_rows(seq BIGINT identity primary key, id BIGINT unique, project TEXT, line TEXT, kind TEXT check in ('decision','go','carried'), request_sha256 TEXT unique, recorded_by TEXT, recorded_at TIMESTAMPTZ)`.
  - The runtime role gets SELECT and INSERT only. One trigger function refuses UPDATE, DELETE and TRUNCATE on all four, also for the owner of the tables.
- Decided: the document is: the lines of the newest import up to and including the first line that starts with `|---`, then `decision_rows` by `seq` descending, then the other imported lines. That is the place where `finish_row::insert_row` puts a new row today, so no line is ever renumbered.

### S1, import and export

- Decided: `plangraph decision import --data-repo DIR --commit SHA [--next N] [--apply]` sends the log of that commit to `POST /v1/decision_import`. Role router or l1 with access to every project. Without `--apply` it prints rows, lines without a row, SHA-256 and the next id, and writes nothing.
- Decided: the request limit `keeper/api.py::MAX_BODY` (1 MiB) stays for every route. The command cuts the log at line ends into parts whose encoded request is at most 900 KiB, sends them with the blob's SHA-256, number and count, and then one closing request. A part that is stored already with the same content is accepted, with other content refused. Parts are not a document: nothing reads them but the closing request.
- Decided: `--apply` first lists the open pull requests of the data repository with the heads `land/d*`, `land/computed-d*` and `decision/D-*` and refuses while one is open, naming it. An unreadable list is a refusal.
- Decided: the closing request joins the parts, checks their SHA-256, writes the import and all lines in one transaction, builds the document from the table and compares it with the joined bytes. A difference rolls back. The same blob a second time writes nothing and answers with the existing import.
- Decided: once `decision_rows` holds a row, an import carries over only what is missing: each row of the log whose id the document does not hold is stored in `decision_rows` with the kind `carried`, its line unchanged, in the order of the log from bottom to top. An id that the document holds with another line is refused and named, and nothing is written. So a time with the source `log` between two switches loses no row.
- Decided: every line is taken as it is, also the two ids with a letter, the stray lines and rows with an unusual number of cells. There is no disposition per row and no excluded list. The bytes must be valid UTF-8 without a NUL and without a carriage return; otherwise the import is refused with the line number.
- Decided: the next id is the largest of `--next`, `finish_row::next_decision` of the document, and one more than the highest id in the refs `refs/decision-ids/*` of the data repository, which the command reads from the remote. Refs that cannot be read refuse the import. `--next` stays for ranges given to sessions outside of the refs.
- Decided: `plangraph decision export [--out FILE]` writes the document of `GET /v1/decision_document` to stdout or atomically to FILE. It is read-only and runs on demand; nothing commits it.

### S1, routes and visibility

- Decided: `POST /v1/decision_rows` takes `project, by, text, why, kind`. Roles router and l1; a worker, a reviewer and every other role is refused. The project must be in the principal's projects, each one when the cell names several. The server sets `recorded_by` from the principal and refuses a request that carries that field.
- Decided: only the role router may store a row with authority beyond its own projects. For every other role these are refused: a `by` cell with the token `operator` (split as `store_runs.py::_operator_authority` does), the fields `Source: operator`, `Waiver:`, `Waives:` and `Waives-seats:` in the text, and `Closes:`, `supersedes D-N` or `withdraws D-N` where the named item or row belongs to a project outside the principal's. An unknown item or row counts as foreign.
- Decided: both kinds are refused with a line break or a bar in any field, besides the row checks of `decision_record.rs`. `kind` `go` is checked with `store_runs.py::go_row_check` inside the Keeper, the check `go-row check` runs, so a row that check refuses is never stored. A `decision` is refused when `land/go_statement.rs::statement` finds a GO statement in it or when it holds `GO-KEYS`. The kind `carried` is refused on this route.
- Decided: the id is taken under the Keeper's write lock in the transaction that inserts the row. `request_sha256` is the digest of project, by, text, why and kind; the same request again answers with the stored id and inserts nothing.
- Decided: `GET /v1/decision_document` answers `{source, import_id, seq, withheld, document}`; `?head=1` leaves the document out; `?since=SEQ` gives the rows above SEQ as `rows: [{seq, line}]` instead. It is bound in `_READ_VERBS` and `KeeperHandler._read` as `python/deployment/undeployed.rs` does. Roles router, l1 and spawner. Router and spawner get everything: the spawner's hosts read the whole log from a clone today. An l1 without access to every project gets only rows whose project cell, split at commas, plus signs, slashes and spaces, names nothing but its projects. All other lines that start with `| D-` are left out and counted in `withheld`; the lines that are no rows are left out for it too.
- Decided: a document with `withheld` above 0 proves nothing about a GO, a waiver or a withdrawal. Every reader that decides something from it (the landing commands, `omniroute_go.rs`, `retirement.rs`, the feeder's grant) refuses it and names the profile. `decision export` refuses it unless `--partial` is given.
- Decided: neither route nor table enters the public snapshot, the web page or the published plan. The snapshot field `decision_text` keeps its present rules.

### S2, readers

- Decided: `decision_reads/head.rs` is the one place that chooses the source. With the source `keeper`, `_read_document` answers from the table for every caller in the Keeper process, inside a request and outside of it, and runs no Git command. Outside of a request (`_fetch_row` under `outside_request_lock`, start checks) it opens its own read connection and never uses `store.conn`. Rule 3.37 is still read from the configured `decisions_file`; a Keeper with the source `keeper` refuses to start when that file is not the decisions log. The document is kept in memory under the key `(import_id, highest seq)`, which one small query reads.
- Decided: the check before COMMIT compares the highest `seq` read with the present one on the same connection. When it moved, the existing repeat of the request runs with its existing limit and messages. There is no network call under the lock.
- Decided: `store_decision_close.py::_fetch_row` is wrapped the same way. `decision_commit_sha` in the closing event is then `keeper:<seq>`, or `import:<id>` for a row that came with the import. `row_sha256` is unchanged. No Python line changes.
- Decided: a failed read of the table is refused as an unreadable document is today. It never falls back to the log.
- Decided: a client takes its source from its own configuration, the key `decision_source` next to the Keeper profile in `site.toml`, default `log`. With `log` it reads and writes as today and asks the Keeper nothing. With `keeper`, `land/go_collect_cli.rs`, `omniroute_go.rs` and `oversight/checks/retirement.rs` take the document from the Keeper. An unreachable Keeper, a 404 of an older Keeper or an answer with `source` `log` is an error that names the Keeper, not a reason to read the log. A file given explicitly by a flag or by the environment is still used.
- Decided: readers outside of the Keeper process:
  - `deployment/admin.rs::migrate` runs while the Keeper is stopped. With the source `keeper` in the Keeper configuration it builds the document through its own database connection with the same function and finds the GO there.
  - `feeder/grant.rs` with `refresh_preview/decision_row.rs`: with the client source `keeper` the rows come from `GET /v1/decision_document`; the check for a withdrawn, missing or ambiguous row is the same code. A failed read is `decision_unreadable`, so no writer starts.
  - `state_shadow/local.rs::decisions`: with the source `keeper` the bookmark is `keeper:<seq>` and the events come from `?since=`. A bookmark that is a commit starts at the `seq` of the switch.
  - `spawner/base_fresh.py::_decision_waives` (frozen Python) keeps reading the log. Its waiver names one exact base and one exact origin commit, so an old row permits nothing new, and after the switch no new one can be given: the start is refused, the safe side. A new waiver becomes possible with the Rust port of that gate.
  - Preview and rehearsal copy the database and the key `decision_source`, so they read the table of the copy; `repos.rs` clones `decisions_file` as today for rule 3.37.

### S3, writers

- Decided: `decision_record.rs`, `land/finish_data.rs::land_row`, `land/go_publish.rs`, `land/go_publish_stale.rs` and `land/go_land.rs` go through one new function `decision_ledger::write`. It asks the source once per call. With `keeper` it posts the row and reads it back through the document; with `log` it does what the caller does today. With `keeper` no changelog line is written, because the row holds the same facts.
- Decided: the import is refused while a row stands in an open pull request, so no publication crosses the switch. A resumed landing (`land/finish_resume.rs`, `land/go_publish_stale.rs`) that finds its row in the document writes nothing; with the source `keeper` one that does not find it posts the row through the Keeper, whatever local state of a branch or pull request it holds.
- Decided: `decision record` prints `D-N in the Keeper seq <n>` and exits 0. The option `--data-repo` is accepted and unused with the source `keeper`.

### Switch and way back

- Decided: at every start with the source `keeper` the Keeper compares the log on the remote's `main` with the document. Every row of the log must be in the document with the same line, else it refuses to start and names the ids and the import command. When the remote does not answer, the last fetched state of the clone is compared and the start log says so.
- Decided: the way back is `"decision_source": "log"` after the export was committed to the log. A Keeper with the source `log` refuses to start when `decision_rows` holds a row that the log does not hold; the message names the missing ids. Going back to a binary without this feature needs the same export first, because such a binary knows no source and reads the log; the documentation says so at the rollback step.
- The live steps, in the documentation and done by the landing session, in this order: this release on every host; the GO row with `MIGRATION N` and the migration; the check in the data repository that refuses changes of the log; no open row pull request; preview, import; `decision_source` in the Keeper's and every client's configuration; one recorded row and one GO row. The way back removes the refusal first.

## State and ownership

- The Keeper database is the only record after the switch. Before it, the log on `main` of the data repository is.
- The in-memory document is a copy and is never written to disk by the Keeper.
- The Keeper assigns ids. The refs `refs/decision-ids/` are not read any more after the switch.

## Call paths

- E1. `plangraph decision import` and `decision export`: `main.rs` to `decision_ledger::run`, then the routes.
- E2. `POST /v1/decision_rows`, `POST /v1/decision_import`, `GET /v1/decision_document`: the two POST routes bound like `spec_gate` in `keeper_policy/refresh_preview/python/claim/spec_gate.rs`, the GET route like `undeployed` in `python/deployment/undeployed.rs`, all with `_require_role`.
- E3. `DecisionsAdapter._read_document` and `store_decision_close._fetch_row`: wrapped in `decision_reads`.
- E4. `plangraph decision record`, `land-train finish`, `go publish`: `decision_ledger::write`.
- E5. `plangraph keeper-restart --deployment-state`: `deployment/admin.rs::migrate`.
- E6. The feeder's grant (`feeder/grant.rs`) and the shadow state (`state_shadow/local.rs`).

## Reuse

- `land::finish_row::{next_decision, insert_row, plain_text, table_row}` and the row checks of `decision_record.rs`.
- `store_runs.py::go_row_check` for GO rows and `land/go_statement.rs` for the refusal in a decision; no third grammar.
- The route binding, `_require_role` and the SQL access of `claim/spec_gate/route.rs`.
- The backup check, the locks and the GO check of `deployment/admin.rs::migrate`.
- The request scope and the repeat of `decision_reads.rs`.
- The Keeper client that `merge-close` uses, with its profiles.

## Non-goals

- `router/DECISIONS.md`, `CHANGELOG.md`, lessons, questions and answers.
- Editing, withdrawing or superseding a stored row; a later row supersedes, as today.
- A page or a search for decisions; the index.
- Deleting the log, the writers through Git or the scripts of the data repository. `tools/md_sync*.py` and `deploy/omniroute/apply.sh` read a file that is given to them and get the export. That follows after two weeks with the source `keeper`.
- Any change of Python lines.
- The live migration, import and switch.

## Tests

New tests run against a real Postgres as `tests/keeper_merge_refresh/deployment/native/migration.rs` does, and against a real bare Git remote where the log is read. All changed rows fail on the base, because table, routes and commands do not exist.

- X1. E5, changed. cargo target plangraph-cli::keeper_decision_rows::one_migration_run_installs_every_missing_version. Asserts B1's result from 29 and from 30, a refused 28, a GO that names 30 refused, and a second run that changes nothing.
- X2. E5, changed. cargo target plangraph-cli::keeper_decision_rows::a_keeper_with_the_log_source_starts_at_30. Asserts B2's result, and that `keeper_schema::at` gives 30 for the tree and the oversight check accepts 30 and N.
- X3. E1, changed. cargo target plangraph-cli::keeper_decision_rows::an_import_gives_back_the_same_bytes. Asserts B3's result with a log above 2 MiB, rows of 2 to 8 cells, `D-1701b`, a stray line, a code fence and a last line with and without a line end; also the preview and the repeated import.
- X4. E1, changed. cargo target plangraph-cli::keeper_decision_rows::a_broken_import_leaves_nothing. Asserts B4's result for a carriage return, invalid UTF-8, a missing part, a part with other content, an open row pull request and an error in the middle of the lines.
- X5. E2, changed. cargo target plangraph-cli::keeper_decision_rows::only_router_and_l1_write_a_row. Asserts B5's result for each role, for a project outside the principal's, for a sent `recorded_by`, for each operator token and foreign effect sent by an l1, for a bar and a line break, and for a GO statement inside a `decision`.
- X6. E2, changed. cargo target plangraph-cli::keeper_decision_rows::two_writers_at_once_get_two_ids_and_a_repeat_gets_the_same. Asserts B6's result.
- X7. E2, changed. cargo target plangraph-cli::keeper_decision_rows::a_stored_row_cannot_be_changed. Asserts B7's result with the runtime role and with the owner role, for UPDATE, DELETE and TRUNCATE.
- X8. E2, changed. cargo target plangraph-cli::keeper_decision_rows::a_scoped_reader_sees_only_its_projects. Asserts B8's result with a row that names two projects and a row with an unknown project cell.
- X9. E3, changed. cargo target plangraph-cli::keeper_decision_rows::a_close_reads_the_row_from_the_table_without_git. Asserts B9's result with a Git remote that does not answer.
- X10. E3, changed. cargo target plangraph-cli::keeper_decision_rows::a_row_written_during_a_request_repeats_it. Asserts B10's result.
- X11. E4, changed. cargo target plangraph-cli::decision_ledger::tests::record_and_go_rows_push_nothing_with_the_keeper_source. Asserts B11's result: the bare remote has the same refs before and after.
- X12. E4, changed. cargo target plangraph-cli::decision_ledger::tests::an_unreachable_keeper_never_falls_back_to_the_log. Asserts B12's result for readers and writers.
- X13. E2, changed. cargo target plangraph-cli::keeper_decision_rows::no_switch_loses_a_row. Asserts B13's result over the whole cycle: stale import refused, `keeper`, the refused way back with a row the log lacks, `log` with two more rows, `keeper` refused, the carried rows, `keeper` again; also an id in the refs above the document's highest.
- X14. E4, preserved. cargo target plangraph-cli::land::finish_flow_tests. Asserts B14's result: the source `log` behaves as on the base, also when no Keeper answers.
- X15. E5, changed. cargo target plangraph-cli::keeper_decision_rows::a_migration_finds_its_go_in_the_table. Asserts B16's result with a log that lacks the GO.
- X16. E6, changed. cargo target plangraph-cli::decision_ledger::tests::a_withdrawn_grant_in_the_table_starts_no_writer. Asserts B17's result, a partial document refused, and the events after a bookmark.

## Acceptance

Command for X1 to X10, X13 and X15: `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test keeper_decision_rows`. For X11, X12, X14 and X16: `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --lib -- decision_ledger decision_record land:: feeder::grant state_shadow oversight::checks`. Unchanged and green: `--test keeper_decision_reads --test keeper_merge_refresh`.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E5 | One run brings the schema from 29 or 30 to N. | X1 |
| B2 | E5 | The merge alone forces no migration and holds no release. | X2 |
| B3 | E1 | The export equals the imported log byte for byte. | X3 |
| B4 | E1 | A failed import leaves no line. | X4 |
| B5 | E2 | Only router and l1 write, only for their projects, under their own name, and only router with the owner's authority. | X5 |
| B6 | E2 | Every row has its own id, a repeat adds none. | X6 |
| B7 | E2 | A stored row stays as it is. | X7 |
| B8 | E2 | A scoped reader gets no foreign row and a count of what is missing. | X8 |
| B9 | E3 | A close needs no Git and no network. | X9 |
| B10 | E3 | A request never commits on an outdated document. | X10 |
| B11 | E4 | Recording a row or a GO pushes nothing. | X11 |
| B12 | E4 | No silent way back to the log. | X12 |
| B13 | E2 | No row is lost at the switch in either direction. | X13 |
| B14 | E4 | With the default nothing changes. | X14 |
| B16 | E5 | A migration after the switch finds its GO. | X15 |
| B17 | E6 | A permission that was withdrawn in the Keeper is gone everywhere. | X16 |
| B15 | E1 | 24 hours after the live switch the data repository has no commit for a decision. | judged: needs the live Keeper / no commit touches the log for 24 hours while at least one row is recorded / the commit list of the data repository and `GET /v1/decision_document?head=1` |
