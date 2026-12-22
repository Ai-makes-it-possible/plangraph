# LE-KEEPER-CANCEL-HOLDS-THE-GLOBAL-LOCK-WHILE-IT-VALIDATES-THE-WHOLE-GRAPH

- plan_source. Batch sb5, pipeline-plan-1100 order, 2026-12-21 at 10:33 UTC. Keeper item `plangraph:LE-KEEPER-CANCEL-HOLDS-THE-GLOBAL-LOCK-WHILE-IT-VALIDATES-THE-WHOLE-GRAPH` in the supplied order.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. ecdd0b79403c83df93adddf3f2cbd083c0ceeed351b8584c7edc146d2752c002
- tree SHA-256. 3be03d58edf135ad53ad9c74210bcc995b7527a3a5cd9ea46eaada8ba606a2ef
- evidence_after_deploy. For two hours after authorized deployment, retain the Keeper invocation and journal bounds. Check for `keeper: lock_hold holder=cancel` and `keeper: lock_wait` rows with `holder=cancel` above two seconds. Use `request_timing` for the cancel request's own wait and hold measurements (`src/plangraph/keeper/timing.py:47–63,105–108,374–398`).

Implementation follows D-7207. Put new behavior in Rust and retire redundant Python by deletion after its supported callers switch.

## Objective

Remove full-graph validation from the keeper's global cancel request lock without committing against stale graph state.

## Decision sources

`src/plangraph/keeper/store_verbs.py::_cancel` calls `_all_items` and `_validate_change` before writing, under the HTTP request timer at `src/plangraph/keeper/api.py:173`. The existing state and epoch check covers the target only. The validator in `src/plangraph/keeper/store_support.py::_validate_change` rejects touched existing and new findings except `depends_on_cancelled`; preserve the D-id repair rules in `src/plangraph/keeper/store_verbs.py::_cancel_repairs`.

## State and ownership

Capture a coherent full graph on a separate committed read connection and build the Rust validation and repair plan while the request lock is parked. Reacquire the writer lock, authenticate/recheck the principal and terminal/epoch guards, then verify an authoritative snapshot fence inside the same transaction as the mutation. The fence must cover graph inputs changed by any writer, including dependent state and edge changes. If it changed, discard the proof and retry from a new snapshot under a bound, or return conflict without mutation. Keep the event-before-terminal-row ordering and settle edge repair, waiver and lease clearing atomically. An exception must roll back the transaction even when called through native bindings.

## Call paths

`plangraph keeper --as ROLE cancel` and direct HTTP go through `src/plangraph/keeper/api.py:586`. Install the native cancellation flow at server construction before its HTTP thread starts. `src/plangraph/keeper/store_ops.py::_execute_ops` owns transactional apply_ops and its final validation. Retain batch semantics and settle legacy path ownership in the question below.

## Reuse

Follow `src/plangraph/keeper/snapshot_io.py::write_snapshot` for releasing the global lock and `src/plangraph/keeper/timing.py::outside_request_lock` for request timing. The suspended block uses its own read connection and never accesses the writer connection. Reuse the same semantic graph validation for direct and batch when their owning Rust port is available.

## Tests

`cancel_large_graph_lets_whoami_return` populates at least 5,000 items, signals when validation starts, measures a parallel Whoami under 1 s and all global request-lock holds for cancel under 250 ms. `cancel_refuses_or_retries_concurrent_dependent_mutation` deterministically changes a dependent edge or state between validation and commit, then asserts no stale write. `cancel_preserves_epoch_and_repair_semantics` compares superseded and ordinary cases, including previously present findings, kept edges and review waiver removal. Check event shape and rollback through the production daemon.

| ID | Rust test | File | Tree status |
| --- | --- | --- | --- |
| X1 | `cancel_large_graph_lets_whoami_return` | `rust/plangraph-cli/tests/keeper_cancel_lock.rs` | new |
| X2 | `cancel_refuses_or_retries_concurrent_dependent_mutation` | `rust/plangraph-cli/tests/keeper_cancel_lock.rs` | new |
| X3 | `cancel_preserves_epoch_and_repair_semantics` | `rust/plangraph-cli/tests/keeper_cancel_lock.rs` | new |

## Non-goals

Keep authorization and cancellation behavior for unrelated valid requests. Scope timing acceptance to the standalone cancel verb and keep the existing all-or-none apply_ops contract.

For mapped documentation, replace existing locking and CLI timing prose in place in `docs/KEEPER.md:165–172,547–555` and put additional detail in `docs/keeper-operations.md`. Keep the shared keeper guide at or below its starting line count (994 at this base), including after combining these specs.

## Acceptance

Run the card command and check both request timings and holder-attributed lock journal lines. Require named log rows and the two-hour authorized production readback from the header.

Resolve each `docs-map.d/<...-fragment>.map` placeholder to the filename derived from its exact source path before implementation. The matching tree row supplies the source and destination (`CONTRIBUTING.md:517`).

## Open questions

- Which snapshot fence already covers every cancellation graph input? Default proposed: use a verified existing revision only if every graph mutation advances it transactionally. Option: add an approved PostgreSQL graph revision/fence as a prerequisite and amend the card for its real files. State/epoch of the target alone cannot establish parity.
- How should batch cancel keep a single implementation while preserving final batch validation? Default proposed: move the shared mutation and repair helper to Rust, with standalone prevalidation and the batch's authoritative final validation as separate callers. Option: block standalone dispatch on the native apply_ops cutover if the shared helper cannot be wired under the frozen-Python rule.

## Change 1: no process or connection under the request lock (D-7482)

This change lands alone and before the graph work above. It changes no Python line.

### Measured

Live keeper, 2026-12-22 (attended-impl-1126): one dry run of the four-operation close batch (edit, legacy_state, add_evidence of kind decision, close_on_decision) held the lock 9183 ms, of which 7 to 9 s were twelve `git fetch origin` runs of the decisions repository in turn (0.5 to 0.75 s each), beside four `git log --grep` runs. Since 08.00 UTC: 68 batches held it 1189 s (46 over 8 s, longest 216 s), `claim` 113 calls 404 s, `close_merged_auto` 332 calls 625 s. `src/plangraph/keeper/evidence_decisions.py::read_decisions_origin` keeps nothing, so every reader of one request fetches again.

Synthetic graph of 8,000 items, PostgreSQL 16, decisions read from a local file (so no fetch shows), milliseconds per phase:

| Verb | total | reads of all items | validations |
| --- | --- | --- | --- |
| close batch, dry run | 1437 | 4 x, 1200 | 2 x, 163 |
| one-operation batch | 1282 | 4 x, 1110 | 2 x, 105 |
| edit title | 429 | 2 x, 307 | 2 x, 86 |
| edit dependencies | 921 | 3 x, 577 | 4 x, 284 |
| define | 666 | 2 x, 523 | 2 x, 90 |
| cancel | 1315 | 3 x, 735 | 6 x, 451 |
| priority | 3 | none | none |

One uncached read of all items takes 224 ms and one `views.validate` 83 ms. That is the second change; it is not part of this one.

### Design

- The daemon installs `keeper_policy/refresh_preview/python/unlocked.rs` before `daemon.run` starts the listener. It replaces `subprocess.run` (the one place the Keeper starts git, gh and helper processes), `DecisionsAdapter._read_document`, the Forgejo and semaphore clients and the git adapter's `commit_exists`, `is_ancestor`, `merge_commit_of`, `trailers` and `writer_trailers`, `context_sources.plan_item_commits` and `Store._landed_writer_families` (adapter reads only).
- Inside `KeeperHandler._request_write` a call that would start under the request lock raises a `BaseException` that unwinds the whole verb (an open transaction rolls back), runs with the lock free, and the verb runs again. An attempt that unwound is discarded and cannot commit, even if a native layer rewrote or swallowed the signal. All checks therefore run in one hold, on the current database state; only external facts come from before it. Of the calls the verb already makes outside the lock only fetches, the decisions reader and the fetching git readers are recorded.
- A recorded answer goes to the identical call only, once per repeat: program or reader, arguments, folder, environment, input and Python call stack, without the time limit. Nothing classifies refs or refspecs, and no fetch marks anything as fresh.
- A fetch that runs drops every older answer read from its repository (the common git directory), so it is read again, also the answer of a reader that fetched itself. That the fetch has run stays and it is not run again, which ends the repeats (attended-impl-1143). A repository that cannot be told never raises: the reader runs, raises its own refusal, and every fetch drops its answer. The `local-check` helper's repository is the one its input names.
- The one exception (attended-impl-1126, priority 1: the log is read once per request): the protected decisions reader does one own read per request, within its own `go_row_read_timeout_s`, at the commit `origin/main` names after its fetch; the document carries that ref and commit, and a repeat of the read is of that commit, not of a newly resolved one. No other helper's answer reaches it.
- The git adapter's fetch cooldown is not read or written. `commit_exists`, `is_ancestor` and `plan_item_commits` of one repository take turns, so one that meets another request's fetch waits for it.
- `phase_finish` stays in one hold, and the Temporal signal is not touched.
- After a repeat, `Store._run` refuses `conflict: <key> changed under the transaction` when a key of the request no longer has the epoch and state it had at the first attempt. Claims keep their own comparison and refusal texts. A failed fetch is recorded like any outcome, so its refusal code and text are unchanged.
- A request that needs more than 1024 deferred reads, or whose deferred reads take longer together than `claim_preflight_s`, is answered `conflict: keeper database is busy`; a process of a deferred read, one started with `Popen` too, gets at most the time that is left, the ref-refresh helper through its input so that its Git ends with it (attended-impl-1144). No read runs past the budget by more than one process start, the helper's start being that one. A first wait on a `Popen` process gets exactly the time left, and only collecting a killed one half a second more; no read runs under the lock. A read after the request committed gives the lock back where it stands, and inside a transaction opened since it is answered busy. A lost database keeps its `ConnectionLost`: 503 and `server.fail()`. The frozen automatic close re-reads the default tip inside each item's transaction, as before.

### Tests

`cargo test -p plangraph-cli --lib -- python::unlocked` (needs a PostgreSQL test database and the built `plangraph` binary).

| Test | Proves |
| --- | --- |
| `a_batch_of_four_fetches_the_decisions_once_and_holds_the_lock_briefly` | one fetch, the log read at the named commit, longest hold under 900 ms with a 1 s fetch |
| `startup::a_write_sent_before_the_ready_hook_starts_nothing_under_the_lock` | the daemon's own start installs the recorder before it listens |
| `refused_and_replayed_requests_fetch_nothing` | no fetch for a forbidden or invalid request, or a replayed receipt |
| `an_item_changed_while_the_reads_ran_is_refused` | a second writer proceeds while git runs; the batch is refused |
| `a_failed_fetch_refuses_with_the_code_and_text_of_today` | same reply as without the recorder, one fetch |
| `a_decisions_read_past_its_configured_time_refuses_as_today` | the deferred read keeps its deadline |
| `the_decisions_document_names_the_ref_and_commit_it_was_read_at` | the result carries what it saw |
| `a_commit_that_exists_only_after_the_fetch_is_verified_in_the_same_request` | no stale miss survives the fetch |
| `a_fetch_another_request_has_on_its_way_does_not_leave_a_commit_unverified` | the cooldown does not decide a concurrent request |
| `handler::a_request_defers_as_many_reads_as_the_limit_and_no_more` | both sides of the read limit; an unwound write is discarded |
| `handler::reads_that_together_take_longer_than_the_request_has_are_asked_to_retry` | one time budget for all reads |
| `handler::a_process_of_a_reader_ends_with_the_time_of_the_request` | no process outlives the budget |
| `handler::the_first_wait_on_a_process_gets_exactly_the_time_that_is_left` | no floor before a kill |
| `handler::a_slow_credential_lookup_ends_with_the_time_of_the_request` | the budget holds for `Popen`, and the child ends |
| `handler::a_slow_ref_refresh_ends_with_its_git` | the helper's Git ends with the request |
| `a_decisions_read_that_is_repeated_reads_the_commit_it_first_named` | the name is resolved once |
| `a_later_fetch_drops_the_answer_of_a_reader_that_fetched_itself` | a reader's own fetch does not protect its answer |
| `handler::two_fetching_readers_of_one_repository_end` | the recorded fetch ends the repeats |
| `seat_evidence_with_an_unknown_merge_repository_is_refused_as_before` | the typed refusal reaches the caller |
| `a_verdict_over_a_merge_of_many_commits_succeeds_in_one_request` | 65 and 200 commits |
| `a_fetch_that_rewrites_the_branch_drops_the_answers_read_before_it` | no answer from before the fetch decides |
| `handler::a_fetch_outside_the_lock_is_not_run_again_by_a_repeat` | repeats end |
| `the_blob_of_a_decisions_read_gets_only_the_time_that_naming_its_commit_left` | one deadline for both processes |
| `handler::a_read_that_fails_after_a_commit_reaches_the_verb_and_the_lock_is_taken_back` | the original failure |
| `handler::a_read_after_a_commit_gives_the_lock_back_or_is_asked_to_retry` | no read under the lock after a commit |
| `handler::a_database_lost_while_the_verb_unwinds_is_answered_503_and_stops_the_server` | the lost connection keeps its exception |
| `handler::a_lost_database_starts_no_read_for_a_request_without_an_item` | the request ends at the loss |
| `a_hundred_deferred_calls_leave_the_reference_counts_as_they_were` | no leaked references or documents |
| `every_writing_verb_starts_nothing_under_the_lock_that_could_leave_it` | each row of the verb table asserts its reply and where it started processes |
| `record::keys::tests` | only the identical call has the same identity; every path into a repository names it |

### Acceptance

Live, a day with closes running: no `retry_after=` line, and apart from `phase_finish` and the inbox signals the `lock_hold` lines of write verbs show only database work.

### Left for the next change

The reads and validation of the whole graph (table above), and with them the sb5 cancel design. A repeated verb redoes its database reads once per new call (in the tests `close_merged` took 38 attempts, a verdict 9 or 10, a four-operation close batch 7), which the graph work makes cheaper. The merge refresh pass (body `refresh`) already runs unlocked and is not recorded; its in-process git is invisible to the audit hook.
