# CODEX-BOOKING-RECOVERY

plan_source: supplied keeper digest, pr15 replan slice, and D-6880 hold
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: 1481d70b3bf10db0191086596a3b56030ef941dfaa4955ea55068f452afcd051
tree SHA-256: 3bb2c39cfb056ebe767a1eb16a6065802a6e7a3565202d44c6c6c739a2e78728
evidence_after_deploy: After the hold is lifted, capture scoped booked and recovered rows from a scheduled approved probe.

## Objective

Retire a booked Codex usage limit only after a scheduled probe proves recovery in the same subscription scope.

## Decision sources

Use the keeper slice and full pr15 replan as the contract for recovery. D-6826 and D-6873 define the slice. D-6880 holds CODEX-BOOKING-RECOVERY and authorizes WRITER-PROBE-RESULT alone from the subsequent split. This is the retained implementation contract for review and future release after a router ruling. Keep the downstream keeper edges and the hold. D-7207 and D-7250 govern the Rust port and caller line. The base already writes successful probe and event retirements in one transaction in `src/plangraph/routing_support/leg_state.py::LegStateStore.record_probe_pass`. Its reservation captures only unscoped 429 rows, and `leg_status` can select liveness or an elapsed reset ahead of unrecovered evidence. `src/plangraph/spawner/leg_probe.py::probe_many` currently permits the Codex interval outside its scheduled-only predicate. `deploy/systemd/plangraph-review-probe.timer:6` is the 15-minute cadence.

## State and ownership

SQLite `leg_events` owns the booking. Reuse row IDs, scope columns and ordering by timestamp and ID. Classify a Codex usage booking from a recognized native usage-limit marker and authenticated Codex harness identity or an explicitly classified provider usage reply at its exact account/combo tuple. A generic 429, credit or auth error stays in its existing class. Existing rows without proof of shared subscription can recover only from defensible exact scope. If even that scope cannot be verified, keep the booking and report the unresolved identity. Do not infer shared credentials from model names, effort suffixes, a generic success, or equal null fields. A booking can outlast its reset. Reset and retry interval govern probe eligibility, while the unresolved booking governs dispatch eligibility. For overlapping bookings report active evidence deterministically by latest retry bound, then latest timestamp and ID.

Reserve inside an immediate SQLite transaction, checking the verified scope's attempts and the 600-second floor before capturing the eligible event IDs and identities. The reservation lives as an attempt row even if the process dies. Close the transaction before running the probe. On a verified success start a new transaction, revalidate the original IDs and their quota classification/scope, add the successful liveness row for the probed key and retire only those captured events. Roll back the entire settlement on any SQL failure. Concurrent inserts, foreign account/combo events, and out-of-generation results remain booked. A quota-refused, failed, aborted or unverified probe creates no recovery. Existing liveness and auth classification applies independently.

## Call paths

Port booking selection, reservation and settlement to a single Rust owner using the existing CLI SQLite support. Keep the existing SQLite filename/schema and read-only status semantics for old databases. Give the compatibility entry `plangraph codex-booking` typed JSON operations `status`, `reserve`, and `settle`. The reply distinguishes ordinary state, a held booking, no eligible attempt and a verified reservation. Persist no new provider credentials. Bind reserve and settle to the same database and attempt identity. Validate the response before adapting it to the current Python return/exception contracts.

Cut over the Codex branch of `LegStateStore.leg_status` and the scheduled recovery reached through `probe_many` by the timer, CLI and MCP. Use the single permitted Rust command call line in each Python file under D-7250. The scheduled call owns reservation, probe execution and settlement end to end. Delete the Codex-specific recovery branches and obsolete plumbing from the existing probe, leaving shared agy behavior intact. The model-specific CLI registration must be integrated with DUP-GATES when both land. Move scope selection, request encoding and reply validation into Rust. The existing scheduled route is `all_reviewers && !all_writers && ids.is_empty()`. Named, writer and dispatch liveness calls may read the booking but cannot reserve or retire it. Require the verified serving harness, account/session and successful response for the exact attempt. Preserve probe cleanup, optional timeout, stale-event behavior and response shape.

## Reuse

Read the full replan and the affected Python cases before cutting them over. Reuse the evidence columns and attempt row conventions of `LegStateStore.reserve_quota_reprobe`, the exact-response branch in `leg_probe.py::probe`, and native Codex classification in `rust/pg-spawnd/src/native_writer_quota.rs::classify` where the caller can provide verified provenance. Keep routing-provider lookup changes and unrelated catalog moves outside this slice.

## Tests

The Rust command tests cover an unresolved Codex limit before and after reset plus liveness in front, verified immediate and sibling recovery, null and mismatched scope, unproven sibling identity, generic 429/auth/credit, retry floor, two concurrent reservation attempts, and a newer booking inserted during a probe. Inject an update failure after writing the first row and assert liveness and all retirements roll back. Prove settlement replay is idempotent. Port the affected cases from `tests/test_leg_probe_w1.py` and `tests/test_spawner_leg_state.py`, including matching ordinary sweep outcomes and no recovery on a named probe. Drive the Rust compatibility command through the scheduled entry and fake transport, and preserve unaffected Python cases.

## Non-goals

Quota snapshots, planner admission changes, provider lookup updates, and deployment while the D-6880 hold stands.

## Acceptance

Following release of the hold, run the card Rust tests and record equivalent scheduled-path outcomes. Deployed evidence must show an unresolved booking surviving reset, one eligible authorized probe at the scheduled cadence, successful atomic retirement and preserved unrelated evidence.
