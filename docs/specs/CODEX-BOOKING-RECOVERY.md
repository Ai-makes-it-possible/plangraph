# CODEX-BOOKING-RECOVERY

plan_source: supplied keeper digest, pr15 replan slice, and D-6880 hold
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: ed88bb122c8c9e8f7e7a7d98947845d8194fa222bb2138d03b4c3307120d300f
tree SHA-256: 47f404b6227b23b7abf8af7831c440118e03170f50404992a4487b918b88d6e1
evidence_after_deploy: After the hold is lifted, capture scoped booked and recovered rows from a scheduled approved probe.

## Objective

Retire a booked Codex usage limit only after a scheduled probe proves recovery in the same subscription scope.

## Decision sources

Use the keeper slice and full pr15 replan as the contract for recovery. D-6826 and D-6873 define the slice. D-6880 holds CODEX-BOOKING-RECOVERY and authorizes WRITER-PROBE-RESULT alone from the subsequent split. This is the retained implementation contract for review and future release after a router ruling. Keep the downstream keeper edges and the hold. D-7207 and D-7250 govern the Rust port and caller line. The base already writes successful probe and event retirements in one transaction in `src/plangraph/routing_support/leg_state.py::LegStateStore.record_probe_pass`. Its reservation captures only unscoped 429 rows, and `leg_status` can select liveness or an elapsed reset ahead of unrecovered evidence. `src/plangraph/spawner/leg_probe.py::probe_many` currently permits the Codex interval outside its scheduled-only predicate. `deploy/systemd/plangraph-review-probe.timer:6` is the 15-minute cadence.

## State and ownership

SQLite `leg_events` owns the booking. Reuse row IDs, scope columns and ordering by timestamp and ID. Classify a Codex usage booking from a recognized native usage-limit marker and authenticated Codex harness identity or an explicitly classified provider usage reply at its exact account/combo tuple. A generic 429, credit or auth error stays in its existing class. Existing rows without proof of shared subscription can recover only from defensible exact scope. If even that scope cannot be verified, keep the booking and report the unresolved identity. Do not infer shared credentials from model names, effort suffixes, a generic success, or equal null fields. A booking can outlast its reset. Reset and retry interval govern probe eligibility, while the unresolved booking governs dispatch eligibility. For overlapping bookings report active evidence deterministically by latest retry bound, then latest timestamp and ID.

Reserve inside an immediate SQLite transaction, checking the verified scope's attempts and the 600-second floor before capturing the eligible event IDs and identities. The reservation lives as an attempt row even if the process dies. Close the transaction before running the probe. On a verified success start a new transaction, revalidate the original IDs and their quota classification/scope, add the successful liveness row for the probed key and retire only those captured events. Roll back the entire settlement on any SQL failure. Concurrent inserts, foreign account/combo events, and out-of-generation results remain booked. A quota-refused, failed, aborted or unverified probe creates no recovery. Existing liveness and auth classification applies independently.

## Call paths

Port booking selection, reservation and settlement to a single Rust owner using the existing CLI SQLite support. Keep the existing SQLite filename/schema and read-only status semantics for old databases. Give `plangraph codex-booking` two CLI operations, `status` and `scheduled-recovery`. Keep `reserve` and `settle` private to Rust. The `scheduled-recovery` request carries the scheduled selection flags, selected Codex leg and probe timeout. Refuse a request outside the existing `all_reviewers && !all_writers && ids.is_empty()` shape. Resolve the effective binding against the selected native route and configured auth context before reservation. The caller's supplied leg or claimed account alone supplies no identity proof. Persist no new provider credentials. Bind reserve and settle to the same database and attempt identity. Return the current probe row shape, including a skip reason when no verified attempt is eligible.

Cut over the Codex branch of `LegStateStore.leg_status` and scheduled recovery reached through `probe_many` by the timer, CLI and MCP. Use the single permitted Rust command call line in each Python file under D-7250. The model-specific CLI registration must be integrated with DUP-GATES when both land. Delete Codex recovery-specific spawn plumbing from the existing probe and leave the shared agy behavior intact. Named, writer and dispatch liveness calls may read the booking. Only `scheduled-recovery` can reserve or retire it.

`rust/plangraph-cli/src/codex_booking/probe.rs::run_scheduled` owns reservation, native execution and settlement. After reservation it initializes one empty private Git checkout and invokes the installed native Codex executable as `exec --json --sandbox read-only --model MODEL -`, forwarding the selected effort if present and the fixed `REVIEW_PROMPT` on stdin. Use the configured native executable and effective auth context for that leg. Use `pg_worker_core::host_command::isolate_git` for initialization and execution and `capture_with_stdin` with an absolute deadline for bounded stdout/stderr and child-group cleanup. Keep the private checkout alive until the child is reaped. On Linux use the parent-death handling already exercised by `rust/pg-spawnd/src/native_writer_session.rs::execute_with_disk_guard` so killing the bridge cannot leave a live attempt behind. Preserve the before/after caller HEAD tripwire from `leg_probe.py::probe` and report a mismatch without restoring the caller checkout.

Require exit 0, a completed JSON turn with an assistant answer exactly `OK`, and agreeing authenticated scope and attempt evidence. A generic success, terminal fallback, malformed stream, timeout, missing native harness, or changed binding cannot settle a booking. Use the attempt's captured identities when deriving the proof, and recheck them at settlement. When the configured auth route cannot corroborate the scope, return an unresolved skip without a recovery launch. Keep the attempted reservation long enough to enforce the 600-second floor if execution or cleanup fails.

## Reuse

Read the full replan and the affected Python cases before cutting them over. Reuse the evidence columns and attempt row conventions of `LegStateStore.reserve_quota_reprobe`. Follow the native executable selection contract in `src/plangraph/routing_support/clients.py::resolve_codex_client`. Expose the strict Codex event parser already used by `rust/worker-core/src/review_text.rs::render_review` for the `OK` check. Preserve its existing review callers and leave terminal fallback on the archival path. Move the classifier from `rust/pg-spawnd/src/native_writer_quota.rs::classify` into `pg_worker_core::codex_quota` and delegate from both entry points. Keep the existing spawner classification tests and cover the extracted classifier in worker-core. Keep routing-provider lookup changes and unrelated catalog moves outside this slice.

## Tests

`codex_booking::scheduled_recovery_reaps_the_native_probe_and_checks_exact_reply` drives `scheduled-recovery` with a fake native executable and verifies argv, private checkout, Git isolation, exact completed response, process-group cleanup after timeout, and a caller HEAD that stays fixed. Verify that an incomplete or malformed stream refuses settlement. The Rust command tests also cover an unresolved Codex limit before and after reset plus liveness in front, verified immediate and sibling recovery, null and mismatched scope, unproven sibling identity, generic 429/auth/credit, retry floor, two concurrent reservation attempts, and a newer booking inserted during a probe. Inject an update failure after writing the first row and assert liveness and all retirements roll back. Prove settlement replay is idempotent. Port the affected cases from `tests/test_leg_probe_w1.py` and `tests/test_spawner_leg_state.py`, including matching ordinary sweep outcomes and no recovery on a named probe. Preserve unaffected Python cases.

## Non-goals

Quota snapshots, planner admission changes, provider lookup updates, and deployment while the D-6880 hold stands.

## Acceptance

Following release of the hold, run the card Rust tests and record equivalent scheduled-path outcomes. Deployed evidence must show an unresolved booking surviving reset, one eligible authorized probe at the scheduled cadence, successful atomic retirement and preserved unrelated evidence.
