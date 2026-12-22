# LE-KEEPER-CANCEL-HOLDS-THE-GLOBAL-LOCK-WHILE-IT-VALIDATES-THE-WHOLE-GRAPH

- plan_source. Batch sb5, pipeline-plan-1100 order, 2026-12-21 at 10:33 UTC. Keeper item `plangraph:LE-KEEPER-CANCEL-HOLDS-THE-GLOBAL-LOCK-WHILE-IT-VALIDATES-THE-WHOLE-GRAPH` in the supplied order.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. a38b0ebd108cc6f1dc36538906891fd48ec7b3087a065c8abd0024c511f9ff85
- tree SHA-256. 3a056122d120fe8c9a43eeaa85ac6fe4162d32f931cb76dcb0a86d9bebd5c208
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

- The daemon installs `keeper_policy/refresh_preview/python/unlocked.rs` before `daemon.run` starts the listener. It replaces `subprocess.run` (the one place the Keeper starts git, gh and helper processes), `read_decisions_origin`, the Forgejo and semaphore clients and `GitAdapter._maybe_fetch`.
- Inside `KeeperHandler._request_write` each call is recorded for that request. A call that would start under the request lock raises a `BaseException` that unwinds the whole verb (an open transaction rolls back), runs with the lock free, and the verb runs again with the recorded outcome. An attempt that unwound is discarded and cannot commit, even if a native layer rewrote or swallowed the signal. All checks therefore run in one hold, on the current database state; only external facts come from before it.
- Only calls that change nothing outside the Keeper leave the lock. `phase_finish` stays in one hold under its own repository lock, a `git push` is never recorded, and the Temporal signal is not touched.
- The decisions log is read at its first use in the verb, once per request. A fetch of `origin main` runs once per request per repository, one key for every spelling, the merged-default-ref helper included. A read naming only object ids, a helper and an HTTP read run once; a fetch or a read of a ref replays in the order it ran. A successful fetch forgets the earlier reads of its repository. Every Python object a request keeps lives in its own dict and list.
- `GitAdapter`'s fetch cooldown does not hold back a request that meets a fetch another request deferred.
- After a repeat, `Store._run` refuses `conflict: <key> changed under the transaction` when a key of the request no longer has the epoch and state it had at the first attempt. Claims keep their own comparison and refusal texts. A failed fetch is recorded like any outcome, so its refusal code and text are unchanged.
- Decision: a read after the request has committed runs under the lock, because repeating would lose what the request reports; the same after 64 attempts. Both print `keeper: call_under_request_lock`. The frozen automatic close re-reads the default tip inside each item's transaction, as before.

### Tests

`cargo test -p plangraph-cli --lib -- python::unlocked` (needs a PostgreSQL test database and the built `plangraph` binary).

| Test | Proves |
| --- | --- |
| `a_batch_of_four_fetches_the_decisions_once_and_holds_the_lock_briefly` | one fetch, longest hold under 250 ms with a 1 s fetch, a read verb still starts git |
| `writes_before_the_ready_hook_and_with_a_stray_refresh_field_are_recorded` | installed before `ready`; only the refresh route is exempt |
| `refused_and_replayed_requests_fetch_nothing` | no fetch for a forbidden or invalid request, or a replayed receipt |
| `an_item_changed_while_the_reads_ran_is_refused` | a second writer proceeds while git runs; the batch is refused |
| `a_failed_fetch_refuses_with_the_code_and_text_of_today` | same reply as without the recorder, one fetch |
| `a_commit_that_exists_only_after_the_fetch_is_verified_in_the_same_request` | the miss recorded before the fetch is read again |
| `a_fetch_another_request_has_on_its_way_does_not_leave_a_commit_unverified` | the adapter cooldown does not decide a concurrent request |
| `a_hundred_deferred_calls_leave_the_reference_counts_as_they_were` | no leaked references |
| `every_writing_verb_starts_nothing_under_the_lock_that_could_leave_it` | each row of the verb table asserts its reply and where it started processes |
| `record::keys::tests` | every spelling of the main fetch has one key; push and fixed reads |

### Acceptance

Live, a day with closes running: no `call_under_request_lock` line outside `close_merged_auto`, and apart from `phase_finish` and the inbox signals the `lock_hold` lines of write verbs show only database work.

### Left for the next change

The reads and validation of the whole graph (table above), and with them the sb5 cancel design. A repeated verb redoes its database reads once per unrecorded call (verdict took 13 attempts in the test), which the graph work makes cheap. The merge refresh pass (body `refresh`) already runs unlocked and is not recorded; its in-process git is invisible to the audit hook.
