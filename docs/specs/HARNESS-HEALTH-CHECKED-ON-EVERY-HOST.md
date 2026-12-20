# HARNESS-HEALTH-CHECKED-ON-EVERY-HOST

plan_source: Keeper digest and operator harness health requirement. Existing review-only scheduled liveness is the starting point.

base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a

card SHA-256: da194d577b42c9a532058d7dab9df5e74641adab88cea6cc48fc2f133e3098d9

tree SHA-256: 9884545a5fbb1f4d879801252023941fc7005c0e6748fe7c86da87bc80bec9f2

evidence_after_deploy: Record two consecutive scheduled inventory passes and one controlled failure and recovery on each registered writer and review host. Read back routing decisions and attended findings.

## Objective

Give each registered work host fresh version, login, smoke-turn and update-drift evidence for every configured writer or reviewer harness and leg.

## Decision sources

The current deploy/systemd/plangraph-review-probe.service calls the Python review-only probe. src/plangraph/spawner/leg_probe.py::probe_many uses registered role legs and booking rules. Build the native expected inventory from the same live registry, expanding allowed role legs per host and preserving model, harness and provider identity. Query versions through the production executable discovery path. Compare the installed version to the operator-controlled floors and targets installed by host sync. Read `harness-health.toml` below the config root returned by rust/plangraph-cli/src/deploy_manifest/report.rs::config. Use `version = 1` and one `[harness.<id>]` table for claude, agy, codex and opencode with required SemVer strings `minimum` and `target`. Require target at or above minimum. The host-sync release inputs supply this file from protected host policy. Seed each floor and target from an operator-approved release before enabling the timer. An enabled harness without its floor and target reports policy coverage unknown and cannot publish a health pass. Keep worker harness.rs::check_version_pins and its PG_HARNESS_VERSIONS exact-pin semantics for their existing startup path. Fetch newest stable release metadata from the official source at most daily and record checked time. An unreadable release source is unknown and the installed minimum remains authoritative. A newer release is drift. A version below the minimum is unavailable. Auth is a bounded harness-specific status check, followed by a fixed synthetic turn using the role and leg adapter used at launch. Repository review smoke must witness a harmless tool call. A different served leg cannot prove the requested leg healthy.

## State and ownership

Use one due-run lock per canonical host and atomic observations keyed by host, harness, role and leg. Publish measured_at, current/minimum/latest versions, auth/smoke/drift statuses and a sanitized reason code. Publish after each bounded probe so one timeout leaves other coverage visible. Reuse leg-state bookings with host qualification and expiry, keeping provider quota independent. The existing LegAdapter gets one native invocation for the replaced local-health projection. Book downtime on the affected host only and clear it after fresh matching success. A due pass older than twice the interval is unknown. Use isolated probe profiles and the existing redact/capture conventions. Auth output and subprocess command lines stay out of the evidence.

## Call paths

Move the existing review probe unit to native pg-spawnd harness-health for both writer and review. Run each command in a disposable Git directory, with an isolated probe profile, no project hooks/plugins and a fixed prompt. The writer prompt requires an exact short sentinel response. The review prompt asks the agent to read one fixture file whose random sentinel is absent from the prompt. Require a matching tool/read event and returned sentinel. A leg's served identity must come from the adapter's model receipt or provider event.

| Harness | Stable release source | Auth check and exact smoke argv |
| --- | --- | --- |
| claude | Latest non-prerelease stable tag from [Anthropic Claude Code releases](https://github.com/anthropics/claude-code/releases). | `claude auth status --json`, then `claude -p --output-format stream-json --verbose --permission-mode plan --model MODEL --tools Read -- PROMPT`. [Claude Code CLI reference](https://code.claude.com/docs/en/cli-reference) |
| agy | Latest entry in the Antigravity CLI section of [Google's Antigravity changelog][agy-releases]. | `agy login --status`, then `agy acp`. Drive the ACP sequence below through stdio. Deny write and unrelated tool requests. [Antigravity CLI reference][agy-cli] · [Agent Client Protocol][agy-acp] |
| codex | Latest stable CLI release tag from [OpenAI Codex releases][codex-releases]. | `codex login status`, then `codex exec --json --sandbox read-only --model MODEL -- PROMPT`, using the configured model plus leg's registered effort. [Codex CLI reference][codex-cli] |
| opencode | Latest non-prerelease stable tag matching the installed major from [OpenCode releases](https://github.com/anomalyco/opencode/releases). | `opencode auth list` is a local presence hint. Auth is proved by the served result from `opencode run --format json --agent plan --model PROVIDER/MODEL -- PROMPT`. Use the installed provider namespace and classify an explicit provider auth error separately from quota and tool failures. [OpenCode CLI reference](https://opencode.ai/docs/cli/) |

For AGY, send `initialize`, `session/new` for the disposable cwd, the exact model-selection request, and `session/prompt`, then shut down the subprocess after the observation. Run `--version` on the same resolved executable in every row. Pin each release source in Rust, cache only release version, checked time and coverage, and bound both fetching and parsing. AGY parsing selects the CLI section only. Provider-backed Claude, AGY and Codex status commands may describe only the account session, so also require the exact provider acknowledgement where the leg uses a gateway or keyed credential. A fixture must assert the actual parsed event IDs, scopes and argv. A build that lacks the pinned command or typed receipt capability reports an unsupported probe, and cannot yield a passing observation.

[agy-releases]: https://antigravity.google/docs/changelog/?tab=cli
[agy-cli]: https://antigravity.google/docs/cli/reference/
[agy-acp]: https://antigravity.google/docs/cli/acp/
[codex-releases]: https://github.com/openai/codex/releases
[codex-cli]: https://developers.openai.com/codex/cli/reference/

Retain the 15-minute cadence, jitter, single-instance and bounded execution. Rotate pending probes fairly when their total time budget is exhausted and report uncovered entries on that pass. Deploy to every registered writer/reviewer host through deploy/manifest.toml and equivalent native Windows task. The normal route probe reads scoped leg-state evidence and the attended oversight check opens deduplicated signals for version floor failure, login failure, smoke failure, excessive staleness and update drift. The show command reads only. An approved host-sync rollout updates executables and gets post-install readback through the same probe path.

## Reuse

Keep pg-spawnd standalone. Reuse rust/pg-spawnd/src/adapter.rs::command and Adapter::run_input for the existing inventory adapter only. That adapter calls the Python spawner CLI and does not own smoke execution. Run the table's smoke commands directly in native Rust with rust/worker-core/src/host_command.rs::capture_with_stdout_limit for version/auth and rust/worker-core/src/stall.rs for subprocess stall/redaction and process-tree cleanup. Use the bounded streaming transport for AGY ACP. Keep host-sync rollout readback, manage-key presence and doc-defined booking contracts.

## Tests

- harness_health::host_local_auth_failure_does_not_book_the_other_host drives the timer CLI and production route readback for two hosts with the same model.
- harness_health::probes_exact_role_and_leg_and_detects_version_drift uses fake executables for all four harnesses. Assert version and auth checks, bounded smoke, rejection of a silently served fallback, oldest-version refusal, latest-unknown coverage and scheduled recovery.
- harness_health::timer_retains_partial_coverage drives the shipped argv, overlapping timers and one timeout, and verifies unrelated fresh observations, attended output and output redaction.

## Non-goals

Manual installers, automatic upgrades, provider-wide outages inferred from one host, and real review seats during probes are outside this slice.

## Acceptance

Run the card command and deployment checks. Show expected host/role/leg coverage, a routing refusal confined to one host and attended recovery after approved host sync.
