# OWNER-ANSWER-NOTICE-REACHES-A-SESSION

- plan_source. Operator-supplied item plangraph:OWNER-ANSWER-NOTICE-REACHES-A-SESSION in the spec-af-2 brief (priority 9, high review). SHA-256 76da436e191eae4d1fec541b9265030b8d2a718953aaf86dd2444025a9223093 (exact supplied title text). The narrower implementation follows the operator's split notice brief.
- base commit. 1861e3e92fc92db0e068ffddf90a865e74af7e19
- card SHA-256. 7389d93f4808253ef42fd4a19ac618fe47f032ffda6077558d29f23b125061f3
- tree SHA-256. 5322904f82696e1c5abe03af3d8e6e308c3e338c9ddf46090cd18079c4dd77b4
- evidence_after_deploy. On coding-vm, observe readiness and one newly saved answer reaching a session's events.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Show when the owner's write service has settings that can address a session. Continue saving and delivering answers independently of the readiness finding.

## Decision sources

`owner_web/mod.rs::start` supplies the default pass folder for delivery. `pass/folder.rs::Folder::knows` defines when delivery recognizes a role. The installed unit invokes `plangraph owner serve` with its default settings path.

## State and ownership

The probe reads the explicit `pass_dir` and the configured or default `overseer_role`. Its ordered results are unset folder, missing or unreadable folder, no known role, unknown overseer role, and ready. It reads directory entries and uses the same file predicate as delivery. The service logs the startup result and transitions after each round. Setup prints one line under `pg-owner-web` with the status or a settings error. The probe has no stored state.

## Call paths

- E1. `plangraph owner serve` → service startup and the delivery worker → notice readiness.
- E2. `plangraph setup check --component pg-owner-web` → installed settings loader → notice readiness.

## Reuse

Keep the service's fallback folder and use the installed settings path, config validation and `Folder::knows` in both callers.

## Tests

- X1. E2, changed. cargo target setup_components::owner_web::owner_web_setup_checks_notice_destination_without_writing. Asserts B1's five outcomes, effective config root and unchanged filesystem.
- X2. E2, changed. cargo target setup_components::owner_web::owner_web_setup_reports_settings_errors_without_values. Asserts B1's file and validation errors without disclosure.
- X3. E1, changed. cargo target owner_web::notice::owner_web_saves_with_each_notice_destination. Asserts B2's durable Keeper save through the service socket with no role, an unknown overseer, and a known overseer.

## Non-goals

Delivery routing, the waiter, and the ledger and seen mark formats are outside the scope.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E2 | Setup reports the relevant setting or ready without writes or value disclosure. | X1 X2 |
| B2 | E1 | The service saves answers in all three folder states. | X3 |
