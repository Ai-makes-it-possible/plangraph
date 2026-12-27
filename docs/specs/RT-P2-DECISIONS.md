# RT-P2-DECISIONS

- plan_source. `plangraph:RT-P2-DECISIONS`, first slice of `plangraph:DATA-REPO-INTO-KEEPER` (owner decision D-4660; owner question of 2026-12-26 why the data repository still gets pushes). SHA-256 3719a649f71f5fb836312becf3582ae10b87b81cf634a8682c878c9839631ac8 (item text of the Keeper on 2026-12-26).
- base commit. fb3faf96d47ce97fbaba94ab6430f80ee9f10b7a
- card SHA-256. c14f9052f5ddff7619fae6ba4b8d546b763e765ef9aa03f238617749e59cc8b3
- tree SHA-256. 00bc2b0d75c528de5ef09e1530be687453af3a0c1c3fab80026e8d8b696dac49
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
- Live. After S3 lands, the landing session rehearses the switch and rollback before running the live steps.

The feeder dispatches the single Keeper item `plangraph:RT-P2-DECISIONS` to one batch writer. Its card covers the full implementation and acceptance check. The writer completes S1, S2 and S3 in order within the batch because they share the daemon, CLI and test targets. Live follows in the landing session with owner authorization for the live changes (B18).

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
  - `decision_imports(id BIGINT identity primary key, commit_sha TEXT, blob_sha256 TEXT, line_count BIGINT, next_id BIGINT, imported_by TEXT, imported_at TIMESTAMPTZ, base_import_id BIGINT, highest_seq BIGINT)`. `base_import_id` is null for a full import and points to the full import for a carry-forward receipt. `highest_seq` is the highest row sequence at verification, or 0 if the table is empty.
  - `decision_import_lines(import_id BIGINT, line_no BIGINT, line TEXT, primary key(import_id, line_no))`,
  - `decision_import_parts(blob_sha256 TEXT, part INT, parts INT, content TEXT, primary key(blob_sha256, part))`,
  - `decision_rows(seq BIGINT identity primary key, id BIGINT unique, project TEXT, line TEXT, kind TEXT check in ('decision','go','carried'), request_sha256 TEXT unique, recorded_by TEXT, recorded_at TIMESTAMPTZ)`.
  - The runtime role gets SELECT and INSERT only. One trigger function refuses UPDATE, DELETE and TRUNCATE on all four, also for the owner of the tables.
- Decided: the latest receipt names the document's full base import, or is the base itself if `base_import_id` is null. Read the base lines up to and including the first line that starts with `|---`, then `decision_rows` by `seq` descending, then the rest of the base. This is where `finish_row::insert_row` puts a new row today. For verification of a receipt, use the same renderer with rows limited to its `highest_seq` (B3, B13).

### S1, import and export

- Decided: `plangraph decision import --data-repo DIR --commit SHA [--next N] [--apply]` sends the log of that commit to `POST /v1/decision_import`. Role router or l1 with access to every project. Without `--apply` it prints rows, lines without a row, SHA-256 and the next id, and writes nothing.
- Decided: the request limit `keeper/api.py::MAX_BODY` (1 MiB) stays for every route. The command cuts the log at line ends into parts whose encoded request is at most 900 KiB, sends them with the blob's SHA-256, number and count, and then one closing request. A part that is stored already with the same content is accepted, with other content refused. Parts are not a document: nothing reads them but the closing request.
- Decided: `--apply` first lists the open pull requests of the data repository with the heads `land/d*`, `land/computed-d*` and `decision/D-*` and refuses while one is open, naming it. An unreadable list is a refusal.
- Decided: the closing request joins the parts and verifies their SHA-256. The server independently fetches the decisions repository's protected `refs/heads/main` from its own configured origin, pins that fetched tip, and reads `router/docs/decisions-log.md` at that commit, following `decision_reads/head.rs::read_at_a_commit` and `store_decision_close.py::_fetch_row`. The submitted commit must equal the fetched tip and all submitted bytes must equal its blob. Refuse a failed fetch, a missing configuration, ref or blob, and either mismatch before publishing an import. Client paths and stale tracking refs supply no proof. The protected blob, independent of client credentials and digest, is what grants imported rows authority (B3, B4).
- Decided: after this verification, finalize under the same write lock as row insertion and request commit. If another import receipt was published during the remote read, refuse and retry from a fresh protected-ref observation. With an empty `decision_rows` table, store the verified blob as a full base. Otherwise retain the last full base and store a new receipt pointing to it. Preserve the original bytes and occurrences of every base id and require exactly one identical line for each id in `decision_rows`. Refuse and name missing or changed ids and additional occurrences. Insert only new ids into `decision_rows` as `carried`, once per id, unchanged and in bottom-to-top log order. In both cases rebuild from the proposed receipt and require byte equality with the verified blob before committing receipt, base lines and carried rows together. An exact replay of the current receipt with the same commit, bytes, sequence and effective next id returns that receipt. The preserved base and byte comparison keep Keeper-written rows from appearing twice when they are already in the rollback export (B3, B13).
- Decided: every line is taken as it is, also the two ids with a letter, the stray lines and rows with an unusual number of cells. There is no disposition per row and no excluded list. The bytes must be valid UTF-8 without a NUL and without a carriage return; otherwise the import is refused with the line number.
- Decided: the next id is the largest of `--next`, `finish_row::next_decision` of the document, and one more than the highest id in the refs `refs/decision-ids/*` of the data repository, which the command reads from the remote. Refs that cannot be read refuse the import. `--next` stays for ranges given to sessions outside of the refs.
- Decided: `plangraph decision export [--out FILE]` writes the document of `GET /v1/decision_document` to stdout or atomically to FILE. It is read-only and runs on demand; nothing commits it.

### S1, routes and visibility

- Decided: `POST /v1/decision_rows` takes `project, by, text, why, kind`. Roles router and l1; a worker, a reviewer and every other role is refused. The project must be in the principal's projects, each one when the cell names several. The server sets `recorded_by` from the principal and refuses a request that carries that field.
- Decided: only the router may store operator authority or authority beyond the principal's projects. For L1, reject the `operator` token in `by` using `store_runs.py::_operator_authority` and the existing operator or waiver fields `Source: operator`, `Waiver:`, `Waives:` and `Waives-seats:`. Resolve every target that a live reader would use, with that reader's field, token boundaries, normalization and alias resolution. Check `Closes:` in the decision cell, including lists and `key@sha`, as `evidence_decisions.py::DecisionsAdapter.closes_with_commits` and `store_close.py` do. Check exact `CLOSE <project:key>` anywhere on the complete rendered line, including `by` and `why`, with `store_decision_close.py::_proof`'s case, boundaries and trailing-period handling. Check item retirement via `Supersedes:` and decision retirement via the `supersedes`, `corrects`, `withdraws` and `replaces` forms in `evidence_decisions.py::_build_book` and `superseded_map`, including the opening self-retirement forms. Check the explicit GO keys and part `keys` read by `store_runs.py` and the legacy full and bare keys recognized by `store_waiver.py::_names_item`. Refuse if any target is unknown or any target project is outside the principal's projects. Run the guard before taking an id. The writer guard covers every spelling and placement that grants authority in a live reader (B5).
- Decided: both kinds are refused with a line break or a bar in any field, besides the row checks of `decision_record.rs`. `kind` `go` is checked with `store_runs.py::go_row_check` inside the Keeper, the check `go-row check` runs, so a row that check refuses is never stored. A `decision` is refused when `land/go_statement.rs::statement` finds a GO statement in it or when it holds `GO-KEYS`. The kind `carried` is refused on this route.
- Decided: the id is taken under the Keeper's write lock in the transaction that inserts the row. `request_sha256` is the digest of project, by, text, why and kind; the same request again answers with the stored id and inserts nothing.
- Decided: `GET /v1/decision_document` answers `{source, import_id, seq, withheld, document}`; `?head=1` leaves the document out; `?since=SEQ` gives the rows above SEQ as `rows: [{seq, line}]` instead. It is bound in `_READ_VERBS` and `KeeperHandler._read` as `python/deployment/undeployed.rs` does. Roles router, l1 and spawner. Router and spawner get everything: the spawner's hosts read the whole log from a clone today. An l1 without access to every project gets only rows whose project cell, split at commas, plus signs, slashes and spaces, names nothing but its projects. All other lines that start with `| D-` are left out and counted in `withheld`; the lines that are no rows are left out for it too.
- Decided: a document with `withheld` above 0 proves nothing about a GO, a waiver or a withdrawal. Every reader that decides something from it (the landing commands, `omniroute_go.rs`, `retirement.rs`, the feeder's grant) refuses it and names the profile. `decision export` refuses it unless `--partial` is given.
- Decided: neither route nor table enters the public snapshot, the web page or the published plan. The snapshot field `decision_text` keeps its present rules.

### S2, readers

- Decided: add the test module when its file is introduced in S2. In `decision_ledger.rs`, declare `#[cfg(test)]`, `#[path = "decision_ledger_tests.rs"]` and `mod tests;` together so X12 and X16 register under `decision_ledger::tests`. S3 adds X11 to that module.
- Decided: `decision_reads/head.rs` is the one place that chooses the source. With the source `keeper`, `_read_document` answers from the table for every caller in the Keeper process, inside a request and outside of it, and runs no Git command. Outside of a request (`_fetch_row` under `outside_request_lock`, start checks) it opens its own read connection and never uses `store.conn`. Rule 3.37 is still read from the configured `decisions_file`; a Keeper with the source `keeper` refuses to start when that file is not the decisions log. The document is kept in memory under the key `(import_id, highest seq)`, which one small query reads.
- Decided: capture `(import_id, highest seq)` with the document read, including a claimed-item close via `store_decision_close.py::_fetch_row`. Immediately before COMMIT compare both fields with the current pair on the transaction's connection under the Keeper write lock shared by import and row insertion. Any difference rolls the write back and takes the existing request retry path with its current limits and messages. An import can change authority while the highest sequence stays fixed, so the comparison uses both fields without network I/O under the lock (B10).
- Decided: `decision_commit_sha` in the claimed-item closing event is `keeper:<seq>`, or `import:<id>` for a base row, using the id of the full base that holds the row. `row_sha256` is unchanged. No Python line changes.
- Decided: a failed read of the table is refused as an unreadable document is today. It never falls back to the log.
- Decided: a client takes its source from its own configuration, the key `decision_source` next to the Keeper profile in `site.toml`, default `log`. With `log` it reads and writes as today and asks the Keeper nothing. With `keeper`, `land/go_collect_cli.rs`, `omniroute_go.rs` and `oversight/checks/retirement.rs` take the document from the Keeper. An unreachable Keeper, a 404 of an older Keeper or an answer with `source` `log` is an error that names the Keeper, not a reason to read the log. A file given explicitly by a flag or by the environment is still used.
- Decided: readers outside of the Keeper process:
  - `deployment/admin.rs::migrate` runs while the Keeper is stopped. With the source `keeper` in the Keeper configuration it builds the document through its own database connection with the same function and finds the GO there.
  - `feeder/grant.rs` with `refresh_preview/decision_row.rs`: with the client source `keeper` the rows come from `GET /v1/decision_document`; the check for a withdrawn, missing or ambiguous row is the same code. A failed read is `decision_unreadable`, so no writer starts.
  - `state_shadow/local.rs::decisions`: with the source `keeper` the bookmark is `keeper:<seq>` and events come from `?since=`. A Git bookmark starts at the seq of the switch. For rollback, publish a `decision_rollback` table with `seq` and `commit` next to `decision_source` in the client's `site.toml`, using the exact exported seq and its protected-main commit. With source `log` and a `keeper:<seq>` cursor, translate only if it equals that exported seq and the configured commit is on the fetched protected main history. Pass that SHA to the existing Git reader and persist its resulting Git cursor with its events using `state_shadow::journal::commit`. A missing mapping, unequal seq or unverifiable SHA leaves the cursor intact and reports the source failure. The Git reader accepts only commit SHAs and scans strictly after the bookmark, so this handoff skips the export itself and keeps every later Git decision visible (B19).
  - `spawner/base_fresh.py::_decision_waives` (frozen Python) keeps reading the log. Its waiver names one exact base and one exact origin commit, so an old row permits nothing new, and after the switch no new one can be given: the start is refused, the safe side. A new waiver becomes possible with the Rust port of that gate.
  - Preview and rehearsal copy the database and the key `decision_source`, so they read the table of the copy; `repos.rs` clones `decisions_file` as today for rule 3.37.

### S3, writers

- Decided: `decision_record.rs`, `land/finish_data.rs::land_row`, `land/go_publish.rs`, `land/go_publish_stale.rs` and `land/go_land.rs` go through one new function `decision_ledger::write`. It asks the source once per call. With `keeper` it posts the row and reads it back through the document; with `log` it does what the caller does today. With `keeper` no changelog line is written, because the row holds the same facts.
- Decided: the import is refused while a row stands in an open pull request, so no publication crosses the switch. A resumed landing (`land/finish_resume.rs`, `land/go_publish_stale.rs`) that finds its row in the document writes nothing; with the source `keeper` one that does not find it posts the row through the Keeper, whatever local state of a branch or pull request it holds.
- Decided: `decision record` prints `D-N in the Keeper seq <n>` and exits 0. The option `--data-repo` is accepted and unused with the source `keeper`.

### Switch and way back

- Decided: at every start with the source `keeper`, try a fresh fetch of protected main as for import. If startup cannot reach or authenticate to the configured remote, read the log at the last successfully fetched protected-main tip for that same origin in the Keeper's configured clone. Pin the tip before reading and log the startup fallback with the fetch failure, cached commit, receipt id and comparison result. For either source require exact byte equality with the latest verified receipt's reconstructed document through its `highest_seq` and verify that document against the receipt digest. A mismatch, missing receipt, missing or unreadable cached state, or invalid protected ref or blob after a successful fetch refuses startup and names the import command. A successful fetch that shows drift cannot fall back to an older tip. The fallback is for startup verification only. Imports still require a fresh fetch and live reads still use the database. Rows with higher seq come from the Keeper write route after that receipt and appear only in the live document (B4, B13).
- Decided: for rollback, pause decision writes and drain the configured shadow collectors through the exported seq while they still use the Keeper. Land the byte-identical export on protected main, record its commit and seq for the bookmark handoff and fetch that commit into each collector's tracking ref before switching to `"decision_source": "log"`. A Keeper with the source `log` refuses to start while any `decision_rows` entry is missing from the log or differs in bytes, naming the ids. Run the first Git scan with the release that supports the bookmark handoff before downgrading a collector to a binary that only understands Git SHAs. The export and drained cursors preserve both ledger rows and pending events across rollback (B13, B19).
- Decided: if carry-forward refuses because the log changed outside the insertion point while `log` was active, stay on `log` and pause decision writes for repair. Rebuild the last verified receipt through its recorded seq and preserve every subsequent Keeper row and every valid new Git row in top-insertion order. Before restoring the remaining bytes from the full base, list each changed or missing line and each duplicate occurrence in the repair pull request with its Git commit, affected id or line and proposed disposition. Require the operator to resolve every change to an existing row. Re-record each authorized change as a new Git row in the same repair, using the markers the live readers accept and verifying that the new row preserves the approved effect. Record any explicit decision to discard an existing-row change in the pull request. Keep the source on `log` while any change lacks a disposition or any approved effect cannot be preserved. Land the reviewed repair on protected main with the decision-log check in its rollback setting. Retry the protected import against the new tip and require byte equality before enabling the check and switching the source. The repair preserves the original base and existing sequences while carrying authorized changes forward as new rows (B13).
- The landing session rehearses both directions using a bare remote and scratch Keeper (B15, B19). On the live system it rolls out the release to all hosts, lands the GO row with `MIGRATION N`, runs the migration, enables the data repository check that blocks changes to the log, verifies there are no open row pull requests, previews and imports, sets the source in the Keeper and every client, and records one decision and one GO. For rollback, remove the data repository check before landing the export while decision writes remain paused.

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
- E7. `RT-P2-DECISIONS.card.yaml` through `plangraph.planner.card.load_cards_yaml` and `plangraph.planner.readiness.check_cards`.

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

- X1. E5, changed. cargo target plangraph-cli::keeper_merge_refresh::deployment::native::migration::one_migration_run_installs_every_missing_version. Asserts B1's result from 29 and from 30, a refused 28, a GO that names 30 refused, and a second run that changes nothing.
- X2. E5, changed. cargo target plangraph-cli::keeper_decision_rows::cutover::a_keeper_with_the_log_source_starts_at_30. Asserts B2's result, and that `keeper_schema::at` gives 30 for the tree and the oversight check accepts 30 and N.
- X3. E1, changed. cargo target plangraph-cli::keeper_decision_rows::an_import_gives_back_the_same_bytes. Asserts B3's result with a real bare remote and a protected blob above 2 MiB, rows of 2 to 8 cells, `D-1701b`, a stray line, a code fence and an optional final line end. Check preview, the verified commit and digest, byte-exact export and a replay that keeps the receipt id.
- X4. E1, changed. cargo target plangraph-cli::keeper_decision_rows::a_broken_import_leaves_nothing. Asserts B4's result by calling the closing route directly as all-project L1 with a correctly hashed unmerged operator or GO blob. Refuse the unmerged commit, the protected commit with forged bytes, an unreadable protected ref despite a cached clone, and an overlapping import that would replace a newer receipt. Keep the carriage return, invalid UTF-8, missing or conflicting part, open row PR and partial transaction cases. Assert the active receipt, rendered bytes and stored rows are unchanged.
- X5. E2, changed. cargo target plangraph-cli::keeper_decision_rows::only_router_and_l1_write_a_row. Asserts B5's result for role, project, attribution, operator fields, invalid row shape and GO kind checks. Use fixtures the live readers accept for `Closes:` lists with `@sha`, exact `CLOSE` in text and non-decision cells with a trailing period, retirement forms and GO scope. For each reject an out-of-project or unresolved target before id allocation, then accept a valid in-scope close and the router's cross-project close. Exercise both claimed and named close readers.
- X6. E2, changed. cargo target plangraph-cli::keeper_decision_rows::two_writers_at_once_get_two_ids_and_a_repeat_gets_the_same. Asserts B6's result.
- X7. E2, changed. cargo target plangraph-cli::keeper_decision_rows::a_stored_row_cannot_be_changed. Asserts B7's result with the runtime role and with the owner role, for UPDATE, DELETE and TRUNCATE.
- X8. E2, changed. cargo target plangraph-cli::keeper_decision_rows::a_scoped_reader_sees_only_its_projects. Asserts B8's result with a row that names two projects and a row with an unknown project cell.
- X9. E3, changed. cargo target plangraph-cli::keeper_decision_rows::cutover::a_close_reads_the_row_from_the_table_without_git. Asserts B9's result with the Git remote made unavailable after startup. Assert the claimed close uses the base import id or Keeper seq that holds its proof and retains the digest of the exact row.
- X10. E3, changed. cargo target plangraph-cli::keeper_decision_rows::repair::a_row_written_during_a_request_repeats_it. Asserts B10's result with two synchronized cases between the proof read and COMMIT. First append a row. Then publish a verified import that changes authority without advancing seq. In both cases the first attempt rolls back and the next attempt re-reads. Remove the close proof in the import-only case and assert no close event or item transition commits.
- X11. E4, changed. cargo target plangraph-cli::decision_ledger::tests::record_and_go_rows_push_nothing_with_the_keeper_source. Asserts B11's result: the bare remote has the same refs before and after.
- X12. E4, changed. cargo target plangraph-cli::decision_ledger::tests::an_unreachable_keeper_never_falls_back_to_the_log. Asserts B12's result for readers and writers.
- X13. E2, changed. cargo target plangraph-cli::keeper_decision_rows::no_switch_loses_a_row. Asserts B13's result over a complete cycle. Start with the verified import, write a Keeper row and restart with it above the receipt's seq. Refuse rollback until the export lands. After the export, add two Git rows, change a non-row line below the insertion point and edit an existing grant in place to withdraw it. Assert startup with the Keeper source and carry-forward both refuse with the receipt and rows intact. Rehearse the repair with both edits listed, keeping the source on `log` until the withdrawal is resolved. Restore the original grant bytes and record the approved withdrawal as a new row. Land and re-import the repair. Assert the base id is retained, the Keeper row keeps its original seq and occurs once, the two new Git rows and the withdrawal are carried in order, the rebuild equals the whole protected blob byte for byte, and startup succeeds. Verify the feeder still refuses the withdrawn grant. Refuse missing or repeated existing ids with no receipt or row changes. Also check an id reserved above the document's highest.
- X14. E4, preserved. cargo target plangraph-cli::land::finish::flow_tests::apply_lands_the_row_through_a_data_pr_then_writes_evidence_and_closes_every_key. Asserts B14's result: the source `log` behaves as on the base, also when no Keeper answers.
- X15. E5, changed. cargo target plangraph-cli::keeper_merge_refresh::deployment::native::migration::a_migration_finds_its_go_in_the_table. Asserts B16's result with a log that lacks the GO.
- X16. E6, changed. cargo target plangraph-cli::decision_ledger::tests::a_withdrawn_grant_in_the_table_starts_no_writer. Asserts B17's result, a partial document refused, and the events after a bookmark.
- X17. E6, changed. cargo target plangraph-cli::state_shadow::local::tests::rollback_maps_keeper_bookmark_to_export_commit. Asserts B19's result using a bare remote. A Git bookmark first resumes at the switch seq. A drained Keeper bookmark maps to the rollback export commit, skips that export and emits the first later Git decision once. Missing, mismatched and unverified mappings refuse the handoff without changing the cursor.
- X18. E6, changed. cargo target plangraph-cli::state_shadow::tests::rollback_bookmark_survives_restart. Asserts B19's result by running the collector's real journal path across rollback and restart. Check the persisted Git SHA and a later event with no duplicate export event or invalid bookmark error.
- X19. E2, changed. cargo target plangraph-cli::keeper_decision_rows::cutover::startup_uses_the_last_fetch_only_when_origin_is_unreachable. Asserts B13's startup result. Import from a bare remote and add a Keeper row above the receipt's seq. With the remote unavailable, assert startup succeeds using the matching last fetched tip, logs the cached commit and receipt id, and serves the later row. Assert import still refuses. Repeat startup with a missing cache, a cached blob that differs, and a successful fetch of a changed protected log while an older matching commit remains available. Assert each startup refuses.

## Acceptance

Run the item card's `check_cmd` for X1 through X19 and the `keeper_decision_reads` and `keeper_merge_refresh` regression suites. It checks Cargo's test listings for every required named case and for a nonempty listing in each regression suite before running the selected tests. The managed writer PostgreSQL wrapper declares the fixture requirement to the feeder and supplies it at test time. One existing regression is reserved for the held-out check.

The card's `heldout_check` selects a repository regression outside the implementation write set. A planner worker runs the command at its workflow gate. For a feeder batch, the reviewer runs the card command on the proposed implementation head before acceptance and records the result with that head in the review record. Both paths use the managed writer PostgreSQL fixture and require Cargo to report the selected regression as passed. A missing fixture, absent test, skip or failure fails the check.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E5 | One run brings the schema from 29 or 30 to N. | X1 |
| B2 | E5 | The merge alone forces no migration and holds no release. | X2 |
| B3 | E1 | The server pins the fetched protected tip, verifies the submitted commit and bytes against it, and rebuilds the same bytes. An exact replay returns the same receipt. | X3 |
| B4 | E1 | Forged bytes or commit, unavailable protected proof, a concurrently changed receipt or a broken import publish neither a receipt nor visible lines or rows. | X4 |
| B5 | E2 | Only router and L1 write under their own names. Before id allocation the project guard recognizes every authority marker live readers accept, including whole-row `CLOSE <key>` and decision-cell `Closes:`. L1 cannot exercise operator authority or target an unknown or foreign item or row. | X5 |
| B6 | E2 | Every row has its own id, a repeat adds none. | X6 |
| B7 | E2 | A stored row stays as it is. | X7 |
| B8 | E2 | A scoped reader gets no foreign row and a count of what is missing. | X8 |
| B9 | E3 | A close needs no Git or network after startup. Its event names the exact base import or stored row and preserves the row digest. | X9 |
| B10 | E3 | Under the write lock, a change to either `import_id` or highest seq rolls back and retries a request that used the document. This includes an import with unchanged seq during a claimed close. | X10 |
| B11 | E4 | Recording a row or a GO pushes nothing. | X11 |
| B12 | E4 | No silent way back to the log. | X12 |
| B13 | E2 | Startup verifies the protected blob exactly through the latest receipt's seq and accepts later Keeper writes. During a remote outage it logs verification against the last fetched state. Rollback requires byte-identical saved rows in Git. Carry-forward keeps the full base and existing rows, inserts only new rows and compares the entire verified blob before publishing. The protected-main repair lists all reverted bytes, records the operator's disposition of each existing-row change and carries forward approved effects in new rows. The source remains `log` until the repair and verified import succeed. | X13 X19 |
| B14 | E4 | With the default nothing changes. | X14 |
| B16 | E5 | A migration after the switch finds its GO. | X15 |
| B17 | E6 | A permission that was withdrawn in the Keeper is gone everywhere. | X16 |
| B18 | E7 | The one implementing card fits the usable share of `1m` and requires an independent held-out check on the implementation head. | judged: planner and review gates / only the Keeper item loads, its readiness verdict is ready, and the exact out-of-scope regression passes with the managed PostgreSQL fixture / `load_cards_yaml`, `check_cards` and the workflow gate or batch review record |
| B19 | E6 | A drained Keeper bookmark maps to the verified rollback export commit and persists a Git bookmark. The export is skipped, the next Git decision emits once, and an invalid mapping preserves the old bookmark. | X17 X18 |
| B15 | E1 | 24 hours after the live switch the data repository has no commit for a decision. | judged: needs the live Keeper / no commit touches the log for 24 hours while at least one row is recorded / the commit list of the data repository and `GET /v1/decision_document?head=1` |
