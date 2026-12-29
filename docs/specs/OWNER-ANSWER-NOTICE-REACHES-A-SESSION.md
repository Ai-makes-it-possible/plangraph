# OWNER-ANSWER-NOTICE-REACHES-A-SESSION

- plan_source. Operator-supplied item plangraph:OWNER-ANSWER-NOTICE-REACHES-A-SESSION in the spec-af-2 brief (priority 9, high review). SHA-256 76da436e191eae4d1fec541b9265030b8d2a718953aaf86dd2444025a9223093 (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. 4ac368e77d4bdb556d830a619d9cc109f4e0a93abd866913c682c497f6527a44
- tree SHA-256. 0437c9e230b6edc644647b284647aa6ff5d03264bf62a5c98bb2e5a979d63949
- evidence_after_deploy. After the owner sets the pass folder and fallback role, read a ready setup check and observe one saved answer in the intended session's events.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Report an unusable owner-answer delivery destination while keeping answer saves available.

## Decision sources

`rust/plangraph-cli/src/owner_web/mod.rs::start` supplies a default folder. `owner_web/deliver.rs::Delivery::send` uses the configured fallback when it cannot reach the asking role. `pass/folder.rs::Folder::knows` defines role registration.

## State and ownership

Register the Linux `owner-answer-notice` component in `deploy/manifest.toml` and `SetupKind`. It applies on computers with a loaded `pg-owner-web.service`, and on an explicit `plangraph setup check --component owner-answer-notice --owner-web-config FILE` invocation for a manually started service. A fleet-wide check on a host without the installed service reports out-of-scope. An unreadable service is unknown. Use systemd's effective ExecStart to find the installed `owner serve` command and its optional `--config` (read only, without evaluating a shell). Without an override use the service's default `owner-web.toml` under its effective XDG configuration home. Share the service's pass-folder and fallback-role parsing, expansion and default logic through `Config`. The check inspects those settings alone and leaves the service credential file unread. Apply treats the component as report-only.

Use a valid regular `ROLE.seen` marker written by the waiter as the registration proof, including a marker containing zero. Inspect it through the existing no-follow folder reader. An events file alone never grants readiness. If the folder is missing, unreadable or has no registered listener, report `pass_dir`. If some listener is registered but the fallback is unknown, report `overseer_role`. Return only setting names and status, never values.

Keep answer storage independent of delivery. In `Delivery::send`, use the same listener witness for the asker and for fallback. If neither is registered, report a pending outcome without appending events or urgent rows and without inserting the key in `Record.sent`. Leave the due answer retryable on the next tick. If an asker is registered, send there even while the fallback is missing. In `follow_up`, an unregistered fallback must neither receive an event nor mark `told`. After registration reuse append-once and send exactly one event, preserving the current grace period and event/acknowledgement rules.

## Call paths

- E1. `setup.rs::run_selected` checks the same destination as `owner_web/mod.rs::start` and `owner_web/deliver.rs::Delivery::send`.

## Reuse

Reuse the pass waiter’s seen mark, folder no-follow reads, append-once and the setup result format. `Folder::knows` currently also accepts events and lock files, so use a separate listener method for this contract.

## Tests

- X1. E1, changed. cargo target owner_web::deliver::setup_reports_undeliverable_destination_without_rejecting_saves. Asserts B1's result. Drive empty, populated without fallback and ready folders through setup and answer save. Assert field-only diagnostics, successful saves, no fabricated fallback events or sent row, then one event after registration. Include an events-only fallback and follow-up retry.
- X2. E1, changed. cargo target setup_contract::owner_answer_notice_scope_and_config_follow_owner_web_unit. Asserts B1's result. Cover a host without the unit, a default service, and a service with a different effective config.

## Non-goals

The owner controls the live configuration change. The check performs no writes or sends.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Setup diagnoses both unusable destinations without exposing values, and saves work in all cases. | X1 X2 |

The card's check command passes.
