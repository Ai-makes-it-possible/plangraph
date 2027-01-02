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

`owner_web/serve.rs::start` supplies the default pass folder for delivery. The installed unit invokes `plangraph owner serve` with its default settings path. `pass/wait.rs::wait` writes the completed wait's seen mark.

## State and ownership

The probe reads the explicit `pass_dir` and the configured or default `overseer_role`. Ready requires a held wait lock and usable pass and delivery files. A valid seen mark without a held lock reports the earlier wait's end time as unknown. The service records the first delivery timestamp before the startup probe and logs readiness transitions after each round. Setup prints the selected settings file and the status or settings error on one line. The probe has no stored state.

## Call paths

- E1. `plangraph owner serve` → service startup and the delivery worker → notice readiness.
- E2. `plangraph setup check --component pg-owner-web` → installed settings loader → notice readiness.

## Reuse

Keep the service's fallback folder and share the installed settings path, config validation and readiness probe between the callers. Delivery continues using `Folder::knows` for routing.

## Tests

- X1. E2, changed. The setup destination, file and permissions tests assert B1's readiness outcomes, effective config root and unchanged filesystem. The fallback delivery test checks that a delivered answer does not establish readiness and that an earlier wait reports its end time.
- X2. E2, changed. The setup settings and proxy tests assert B1's file and validation errors without disclosure.
- X3. E1, changed. cargo target owner_web::notice::owner_web_saves_with_each_notice_destination. Asserts B2's durable Keeper save through the service socket with no role, an unknown overseer, and a known overseer.
- X4. E1, changed. The service stderr tests assert B3 with a usable default folder, during the overseer's first wait and after it ends. The startup tick test covers an answer that becomes due during the startup probe.

## Non-goals

Delivery routing, the waiter, and the ledger and seen mark formats are outside the scope.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E2 | Setup reports the relevant setting, or ready, while leaving the files untouched and omitting setting values. | X1 X2 |
| B2 | E1 | The service saves answers in all three folder states. | X3 |
| B3 | E1 | The service names an unset setting even when delivery uses the default folder, and logs each readiness transition once. | X4 |
