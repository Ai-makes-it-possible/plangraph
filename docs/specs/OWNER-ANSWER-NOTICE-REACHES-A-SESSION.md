# OWNER-ANSWER-NOTICE-REACHES-A-SESSION

- plan_source. Operator-supplied item plangraph:OWNER-ANSWER-NOTICE-REACHES-A-SESSION in the spec-af-2 brief (priority 9, high review). SHA-256 76da436e191eae4d1fec541b9265030b8d2a718953aaf86dd2444025a9223093 (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. 9bc2a88ba93308b7a09fafe2e92704ecc950f327dfc8a8df91f544ee4a534f2f
- tree SHA-256. f33e76c24db963d10206d4feab7004e5a1b51341e1d10cb720bc365a5dc59b24
- evidence_after_deploy. Observe one saved answer reaching its waiting session under the deployed pass-folder settings.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Deliver a saved owner answer only to a registered listener and retry while none is registered.

## Decision sources

owner_web/deliver.rs::Delivery::send uses pass/folder.rs::Folder::knows, which accepts a bare events or lock file. pass/wait.rs::wait holds ROLE.lock during the wait and writes ROLE.seen after it ends.

## State and ownership

Use a separate Folder listener predicate. Registration is a valid nonnegative integer in a regular ROLE.seen file, including zero, or a held ROLE.lock. Open existing files with folder::open, without create or symlink following. Probe the lock nonblocking with the same exclusive lock API as wait. WouldBlock proves the lock is held. A successfully acquired lock is dropped immediately and contributes no witness. An invalid marker, bare events file, unheld lock or unrelated open error contributes no witness.

In Delivery::send prefer the registered asker. Otherwise send to the configured fallback only if registered. If neither has a witness, leave the answer saved and due, with no event, urgent line or sent record. Use the existing per-key log for pending delivery. In follow_up, defer escalation until the fallback registers while preserving already-sent state. Keep the normal grace, append-once and acknowledgement semantics. A later tick retries the same save and appends exactly one line.

## Call paths

- E1. owner_web/deliver.rs::Delivery::tick → send or follow_up → the new pass/folder.rs listener predicate.

## Reuse

Reuse the waiter lock, regular-file reader and append-once behavior. Update the existing delivery fixtures so a fallback expected to receive an event has a real witness.

## Tests

- X1. E1, changed. cargo target owner_web::deliver::a_first_wait_lock_routes_the_answer_to_its_asker. Asserts B1's result. Hold the lock through a first wait without a seen marker, register a fallback, and assert delivery to the asker. Cover an unheld lock and events-only file.
- X2. E1, changed. cargo target owner_web::deliver::a_saved_answer_waits_for_a_registered_destination. Asserts B1's result. Save with no registered listener, show no fabricated event or sent row, then register and retry. Exercise follow-up waiting for fallback registration and assert deduplication on later ticks.

## Non-goals

Setup diagnostics and the owner's live configuration change follow separately.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | First-wait listeners receive answers and saved answers remain pending until a listener is registered. | X1 X2 |
