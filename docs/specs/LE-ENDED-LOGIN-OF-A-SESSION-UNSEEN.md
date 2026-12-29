# LE-ENDED-LOGIN-OF-A-SESSION-UNSEEN

- plan_source. Operator-supplied item plangraph:LE-ENDED-LOGIN-OF-A-SESSION-UNSEEN in the spec-af-2 brief (priority 9, standard review). SHA-256 6263258401ece7c49e71ee14e7ed7fccd197f9ce8a7e9974dabe5267e7908d06 (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. 370f4316ed4818f56a03c5c2baa8b77f2a97c6686a5e92c9986fccdf5c43f6fb
- tree SHA-256. 20934c2a181019e71919e3b7612d62d513d56c1f4e21bb1ca0f16f939b253e1b
- evidence_after_deploy. Inject a synthetic coordinating-session record on a second computer and observe one finding within ten minutes.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Report ended or soon-ending Claude logins for coordinating sessions through the existing oversight census.

## Decision sources

`rust/plangraph-cli/src/oversight/checks/sessions.rs::evaluate_census` drives `session.silent` every five minutes per `oversight/runtime_checks.toml`. `sessions/local.rs::read_one` already resolves transcript paths and `tail_rows` reads recent events.

## State and ownership

Extend the same census to inspect the newest complete Claude answer event from a coordinating session. Require provider error provenance plus a recognized exact login status. Treat ordinary prose and quoted examples as ordinary answers. A newer successful answer clears the condition. Aggregate one finding per computer with affected sessions, earliest observed onset and the action to sign in again on that computer. For structured provider expiry, warn at 24 hours or less and show unknown expiry when the provider omitted it. Preserve unreadable transcript and peer states explicitly. Allowlist status, time, session identifier and action in the finding.

## Call paths

- E1. `sessions/local.rs::read_one` and the existing peer census → `sessions.rs::evaluate_census` → oversight alarm.

## Reuse

Reuse the census, transcript tail and five-minute schedule, and the existing oversight finding and alarm path.

## Tests

- X1. E1, changed. cargo target plangraph-cli::oversight::checks::sessions_tests::ended_claude_logins_are_reported_once_per_computer. Asserts B1's result. Two ended sessions on one peer yield a single finding. A quoted message or later good answer clears only its own session. Unreadable data stays unknown.
- X2. E1, changed. cargo target plangraph-cli::oversight::checks::sessions::local_tests::login_reading_uses_provider_status_and_expiry_only. Asserts B2's result. Test known expiry in 23 and 25 hours, unknown expiry, and ensure raw transcript text is absent.

## Non-goals

The check reads session evidence only. Credential files, automated login, restarts, idle project and remote-control detection belong outside it.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | One actionable finding per affected computer, with honest unreadable results. | X1 |
| B2 | E1 | Structured expiry triggers the warning and finding text stays restricted. | X2 |

The card's check command passes.
