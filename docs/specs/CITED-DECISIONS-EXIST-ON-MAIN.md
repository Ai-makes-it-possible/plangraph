# CITED-DECISIONS-EXIST-ON-MAIN

- plan_source. Supplied item plangraph:CITED-DECISIONS-EXIST-ON-MAIN, priority 8, review tier standard. SHA-256 d6128c69a7a6e20164ae71222bd77df464b05fc3dad5d982c4ccf39d169e3a04 of the Markdown from Objective through Open questions.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. 79cb2ca10c53a3ca136155539d835f6826789ac753c170358a410b6fa795d196
- tree SHA-256. bb31e7b6f99a0c98004f3c0db341ce917ff59ca9f4ebf076bfaeeea29792d8bd
- evidence_after_deploy. Fixture evidence at the controller admission boundary suffices for this slice. Record the first ordinary deployment readback through the existing release procedure.

## Objective

Queue admission refuses protected trailer citations absent from the authoritative decision log.

## Decision sources

The supplied first criterion governs Gate-Edit, Python-Edit, Test-Removal and GO. The Rust language policy in `pg-policy/src/lib.rs::check` reads its base index for language authorization. The controller must also confirm each decision cited in real trailer records against one protected decisions-main snapshot, using exact row IDs. PR #1707 changes specifications only.

## State and ownership

Resolve the reviewed base and proposed head in the candidate repository, read trailers for every introduced commit, and read one pinned protected decisions log from the controller’s protected checkout. Use `--data-repo` for direct queue-admit, and forward the controller’s explicit `PG_LAND_QUEUE_DATA_REPO` configuration in the timer path. Missing configuration refuses any candidate with a governed citation. If citations exist and the log or commit range cannot be verified, refuse with the missing input. A malformed, absent or ambiguous ID refuses with the commit and trailer. A candidate with no governed citation needs no log. Only enqueue after the existing final head and base recheck.

## Call paths

Apply the guard in `queue_admit.rs::run_hooked` before preview success or apply enqueue for a new candidate. Preserve existing queued-record readback. Report citation refusal distinctly in `land_queue/send.rs::send`. Use the same guard during apply and preview.

- E1. land-train queue-admit through the existing fixture.

## Reuse

Reuse the verified decisions snapshot reader in `go_publish_snapshot.rs::decision_snapshot` and `finish_row.rs::DECISIONS_LOG`. Read Git trailer records through Git's trailer parser. The Python commit gate stays frozen.

## Tests

- X1. E1, changed. cargo target deploy_guard_core::queue::queue_admission_binds_head_and_overdue_deployment. Asserts B1's observable result. Missing or duplicate rows and an unreadable log refuse with no enqueue. An exact row allows admission, and D-1234 in commit prose creates no citation.

## Non-goals

Proposed follow-ups DECISION-LOG-ROWS-APPEND-ONLY and DECISION-LOG-PR-STALE-FINDINGS own the data-repository row check and the delayed or conflicted publication alert.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Missing or duplicate rows and an unreadable log refuse with no enqueue. An exact row allows admission, and D-1234 in commit prose creates no citation. | X1 |

Mechanical check runs the exact existing cases listed in the card. Extend the changed cases before implementation and record their failing and passing results.

## Dispatch prerequisites

- Held at dispatch false

## Open questions

None.
