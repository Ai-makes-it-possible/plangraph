# OWNER-ANSWER-NOTICE-REACHES-A-SESSION

- plan_source. Operator-supplied item plangraph:OWNER-ANSWER-NOTICE-REACHES-A-SESSION in the spec-af-2 brief (priority 9, high review). SHA-256 76da436e191eae4d1fec541b9265030b8d2a718953aaf86dd2444025a9223093 (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. 7663213189de5b39a93db4d51b7965278f082adc353f43f7a7dbb73ba7f808d0
- tree SHA-256. 02625209299fe53cf80f1b5bb28dd5380500d6ae45a84f1e86dc753af3ca46bd
- evidence_after_deploy. After the owner sets the pass folder and fallback role, read a ready setup check and observe one saved answer in the intended session's events.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Report an unusable owner-answer delivery destination while keeping answer saves available.

## Decision sources

`rust/plangraph-cli/src/owner_web/mod.rs::start` supplies a default folder. `owner_web/deliver.rs::Delivery::send` uses the configured fallback when it cannot reach the asking role. `pass/folder.rs::Folder::knows` defines role registration.

## State and ownership

Share the service's effective config resolution with `plangraph setup check` via an `owner-answer-notice` component. A missing, unreadable or empty pass folder reports `pass_dir`. A populated folder without the fallback role reports `overseer_role`. A registered fallback reports ready. Emit setting names and result only. The service still starts and saves, and its delivery tick stays retriable until a listener appears. Keep durable save and notice acknowledgement separate.

## Call paths

- E1. `setup.rs::run_selected` checks the same destination as `owner_web/mod.rs::start` and `owner_web/deliver.rs::Delivery::send`.

## Reuse

Reuse `Folder::knows`, answer delivery retry and the setup component result format.

## Tests

- X1. E1, changed. cargo target owner_web::deliver::setup_reports_undeliverable_destination_without_rejecting_saves. Asserts B1's result. Drive empty, populated without fallback and ready folders through setup and answer save. Assert field-only diagnostics, successful saves and one event after the listener registers.

## Non-goals

The owner controls the live configuration change. The check performs no writes or sends.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Setup diagnoses both unusable destinations without exposing values, and saves work in all cases. | X1 |

The card's check command passes.
