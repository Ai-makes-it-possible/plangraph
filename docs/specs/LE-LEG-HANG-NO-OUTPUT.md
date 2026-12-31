# LE-LEG-HANG-NO-OUTPUT

- plan_source. Supplied item plangraph:LE-LEG-HANG-NO-OUTPUT, priority 8, review tier high. SHA-256 b4e62af519004b8033bf4693f4adcd374354553a1cfba5b3050b5992ff6c8495 of the Markdown from Objective through Open questions.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. 7358fdf3a7129752d4305cb9253fb28322ae2a1d96bb40484efae019684a0c54
- tree SHA-256. 0fa9b04aaf5ae5144523cb4c4452b8af074abf34c5d3b5afd858e22a1dd0c8f2
- evidence_after_deploy. After merged green CI and one review ACCEPT, retain rollout evidence of supervised launch paths and the configured threshold. Offline fake harness proves deadline and failover without consuming live quota.

## Objective

Implement and review startup supervision stops a silent leg and tries the next fixed leg, with bounded timing and per-leg receipts.

## Decision sources

`native_writer_session.rs::execute_with_disk_guard` owns native capture and child cleanup. `stall_probe.py` and `worker-core/src/events` supply harness event classification. `spawn.rs` and review fallback track ordered legs. Keep the same card, sandbox, seat and worktree protections across attempts.

Fetched main 43b11372 changes native writer/checkout claim registration and batch step actions. Integrate the timeout before dispatching the next leg and preserve their release/renewal and single-owner fences.

## State and ownership

Use a positive configured `first_tool_timeout_seconds` default 600, from trusted spawner config. Start a fresh monotonic deadline after each new leg child spawn. Native resumed turns (`session.is_some()`) are outside startup supervision. Codex recognizes `item.started`/`item.completed` item types `command_execution`, `tool_call`, `function_call` (existing session/stall_probe), and explicit `mcp_tool_call`, `web_search`, `file_change` wire cases as proposed fixture-backed extensions, subject to authorized harness schema confirmation. OpenCode accepts `type=tool_use` through `events/opencode.rs`; other harnesses use their existing structured call/result or function-call adapter. Step/turn-start, prose, malformed or nested output do not count. Use launch-specific log offset and bounded framer. Poll order: try_wait, consume complete new frames, disk guard, then deadline if child still alive and no event. Supply an injected `now: impl Fn() -> Instant` to execute_with_disk_guard via execute (production Instant::now); schedule the fixture poll without real sleeps.

## Call paths

Use the Rust supervisor for fresh native, checkout and review legs, including any existing adapter child via the Rust-owned process supervision boundary. On deadline, kill and reap the entire owned group, release leg resources and write `no_tool_event_10m` before trying the next allowed ordered leg once. Preserve the deadline’s semantic reason when config differs. Atomically record each attempt’s leg/model/start/stop/reason under one chain identity with no duplicate leg and no false `served_model`. Preserve `served_model` from the actual accepted work. A chain exhausted by this reason returns status failed and last `no_tool_event_10m`, not the unrelated max-run timeout.

- E1. Actual native wait loop and harness evidence parsing.
- E2. Implement and review route supervision, cleanup and persisted attempt chain.

## Reuse

Use `events::Framer`, harness readers and child cleanup, worker-core run chain records, and existing review fallback order. New harness recognition is fixture-tested; open event formats need confirmation before enabling the deadline there.

## Tests

- X1. E1, changed. cargo target pg-spawnd::native_writer_host::session::tests::native_turn_creates_cargo_target_before_starting_codex. Asserts B1's observable result. Use fake harness with start-only, split command/tool and minute-9 tool evidence at injected clock, old-attempt frame, resumed turn and disk refusal precedence. Assert original isolated target and process-group reap.
- X2. E2, changed. cargo target pg-spawnd::launch::tests::startup_deadline_advances_the_same_card_once_per_leg. Asserts B2's observable result. Drive implement and review with two fake harness adapters, a short configured clock, early-tool control, start-only chain and no double-start. Assert terminal reason, start/stop per leg, resources reaped before next child, and served model attributed to real work.

Use the card command in the implementation checkout. Record the selected test count, red on the base, and green on the implementation. Offline fixtures use synthetic inputs.

## Non-goals

Existing max-run timeout and post-tool silence rules retain their own triggers.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Start-only child is reaped at the deadline. Early tool, resume and disk guard controls keep their semantics. | X1 |
| B2 | E2 | Fixed route tries each leg once on startup silence and preserves per-leg evidence and the final startup reason. | X2 |

## Dispatch prerequisites

- Held at dispatch false

## Open questions

The reviewed base does not establish all Codex wire item names or all legacy harness ownership boundaries. Verify event samples and wire the existing Rust supervisor to those entry points before shipping. Where frozen Python currently owns the child, select a compliant Rust port with at most one delegation line and add its exact path to implementation scope before dispatch.
