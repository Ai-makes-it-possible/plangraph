# LE-ENDED-LOGIN-OF-A-SESSION-UNSEEN

- plan_source. Operator-supplied item plangraph:LE-ENDED-LOGIN-OF-A-SESSION-UNSEEN in the spec-af-2 brief (priority 9, standard review). SHA-256 6263258401ece7c49e71ee14e7ed7fccd197f9ce8a7e9974dabe5267e7908d06 (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. 0d1a534f07c2d10a1ee41da92236005a25f6b194d77ce82886048f8ae862af58
- tree SHA-256. ba121d0d1308ff688fb56a2e1560e89d05d852eb1e45bc9aa03ae1ca6e6e1ecc
- evidence_after_deploy. Inject a synthetic coordinating-session record on a second computer and observe one finding within ten minutes.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Report ended or soon-ending Claude logins for coordinating sessions through the existing oversight census.

## Decision sources

`rust/plangraph-cli/src/oversight/checks/sessions.rs::evaluate_census` drives `session.silent` every five minutes per `oversight/runtime_checks.toml`. `sessions/local.rs::read_one` already resolves transcript paths and `tail_rows` reads recent events.

## State and ownership

Register `session.login` as a separate check in the existing session evaluator and built-in schedule, period 300 seconds, hosts all, recipient overseer, clear after one complete healthy sample. Keep one `session.login:<computer-id>` finding on the source host using the existing runner identity, remote inbox collection and urgent fleet-message route. Each host reads only its own launch records. The all-host inbox and collector preserve unreachable hosts as stale. Install and enable the existing oversight timer on every launch host in the authorized rollout. Verify the registry's launch hosts all report a current heartbeat for this check.

Use the live Claude records selected by `sessions/local.rs::read`. Identify coordinating sessions from tracked Claude launch records. Include `session_role` in the host’s `expected_roles` set and non-worker named interactive sessions. Exclude explicit implement and review runs. Report a legacy record with insufficient class or role data as unreadable. Run this reading on Linux launch hosts, including registered WSL guests. Resolve handle, role and transcript using `Record` and `read_one`. Read the newest complete top-level assistant answer, excluding side chains. A provider error requires `isApiErrorMessage: true` or the provider's `message.model: "<synthetic>"` marker with `error: "authentication_failed"`. Under that provenance accept only an exact allowlisted user-visible message after trimming: `Login reached its time limit` or `Not logged in · Please run /login`. Treat the other auth error shapes as unknown, and a newer ordinary successful answer as recovery. Ordinary prose, user text and tool content never trigger the ended state.

Read expiry only from a complete top-level `auth_status` transcript record from the Claude provider, with `provider` equal to `claude`, `status` equal to `logged_in`, an RFC3339 `timestamp`, and optional RFC3339 `expires_at`. Accept that typed record at the transcript reader boundary. This optional input contract covers providers that supply expiry. The current transcript consumer has no confirmed expiry producer. Use only the newest such provider event. A valid future expiry at most 24 hours away warns. Treat absent or malformed expiry as unknown. A normal successful answer after a prior end clears that end. A known past expiry counts as ended only with matching provider login failure. Never derive expiry from assistant prose, login files or generic rate limits. Publish only normalized state, safe session IDs, onset and expiry, and one action to sign in to Claude on the affected computer. Preserve unknown transcript reads independently so a healthy peer cannot clear an unreadable host or session.

## Call paths

- E1. Host-local `sessions/local.rs::read_one` → new `session.login` entry in `sessions.rs::evaluate_census` → existing urgent alarm and `oversight inbox --hosts all`.

## Reuse

Reuse the census, transcript tail and five-minute schedule, and the existing oversight finding and alarm path.

## Tests

- X1. E1, changed. cargo target plangraph-cli::oversight::checks::sessions_tests::ended_claude_logins_are_reported_once_per_computer. Asserts B1's result. Run local checks for two fixture computers and collect their inboxes. Two ended sessions on one computer yield a single finding for that computer. A quoted message or later good answer clears only its own session. Unreadable data stays unknown.
- X2. E1, changed. cargo target plangraph-cli::oversight::checks::sessions::local::tests::login_reading_uses_provider_status_and_expiry_only. Asserts B2's result. Test known expiry in 23 and 25 hours, unknown expiry, and ensure raw transcript text is absent.

## Non-goals

The check reads session evidence only. Credential files, automated login, restarts, idle project and remote-control detection belong outside it.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | One actionable finding per affected computer, with explicit unreadable results. | X1 |
| B2 | E1 | Structured expiry triggers the warning and finding text stays restricted. | X2 |

The card's check command passes.
