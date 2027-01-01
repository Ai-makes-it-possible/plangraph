# LE-ENDED-LOGIN-OF-A-SESSION-UNSEEN

- plan_source. Operator-supplied item plangraph:LE-ENDED-LOGIN-OF-A-SESSION-UNSEEN in the spec-af-2 brief (priority 9, standard review). SHA-256 6263258401ece7c49e71ee14e7ed7fccd197f9ce8a7e9974dabe5267e7908d06 (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. e641066e317f9f71c6ff6ded07bece60aef140c4459326c3b34ad03d83a22dee
- tree SHA-256. 43b7907cdd0cc865dac063d9daafab79352d768ab2e4a912583831acb7993811
- evidence_after_deploy. Inject a provider-shaped ended-login record for a configured coordinating role and observe an urgent finding within ten minutes.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Report a tracked coordinating session's ended Claude login through the existing oversight census.

## Decision sources

sessions/local.rs::read_one already validates tracked launches and resolves a transcript. Record::agent uses agent, then harness, defaulting to Claude for historical records. sessions/local.rs::session_role resolves name, then role, then the prefix of session_name before a numeric suffix.

## State and ownership

For the login check, include live Claude launches whose resolved role is in the oversight config's expected_roles. Exclude role or resolved role equal to implement, review or research. An unresolved role on an otherwise live Claude record contributes unknown. Other resolved roles outside expected_roles are out of scope. There is no interactive flag in record.rs, so the configured coordinating roles bound the first release.

Read the newest complete, newline-terminated top-level assistant message from the existing bounded transcript window, excluding side chains. Count an exact trimmed Login reached its time limit or Not logged in · Please run /login only when the envelope has isApiErrorMessage true or message.model is "<synthetic>" with error authentication_failed. Extract text from the message's text content only. A newer ordinary successful assistant message clears that session. User text, quoted prose and tool content cannot trigger the finding. Unrecognized provider errors or unreadable transcript evidence contribute unknown and cannot clear the finding.

## Call paths

- E1. sessions/local.rs::read_one → sessions.rs::evaluate_census → session.login on the existing five-minute schedule with urgent overseer delivery and the all-host inbox. Emit one finding per source computer with safe session IDs, onset and the sign-in action. Preserve incomplete-host reporting.

## Reuse

Use the existing local launch census, transcript tail and finding machinery. There is no verified auth_status expiry producer in this repository. The proposed expiry item must establish a structured producer before enabling a soon-ending warning.

## Tests

- X1. E1, changed. cargo target plangraph-cli::oversight::checks::sessions_tests::ended_claude_logins_are_reported_once_per_computer. Asserts B1's result. Evaluate two fixture computers, combine their inboxes, and show one finding per affected computer. Include first and legacy role-field forms, excluded worker role, unreadable data and successful recovery.
- X2. E1, changed. cargo target plangraph-cli::oversight::checks::sessions::local::tests::login_reading_requires_a_provider_error. Asserts B1's result. Cover both exact messages, normal prose, tool content, side chains, malformed records and a newer successful answer. Assert raw transcript content is absent from output.

## Non-goals

Expiry warnings and credential handling follow separately.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A provider-confirmed ended login produces one actionable finding per affected computer. | X1 X2 |
