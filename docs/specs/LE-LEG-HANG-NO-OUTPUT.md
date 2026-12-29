# LE-LEG-HANG-NO-OUTPUT

- plan_source. Supplied item plangraph:LE-LEG-HANG-NO-OUTPUT, priority 8, review tier high. SHA-256 4127dbae3a2ca7f14ba1090ee5f8177682515c3f92a44da6b65463d39fbd7818 of the item block in the supplied brief.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. 530760c70ac6e1df93407981305b1344a6de7bebd1a1ae333c2c123a2ddb6687
- tree SHA-256. 87d28717c317d6efb9bc55296dec22f9c179fce486b430ca75dbd0e418804c4c
- evidence_after_deploy. Retain the fixture’s stopped process, terminal reason and early-tool control. Site observation belongs to the ordinary rollout.

## Objective

A newly launched native Codex writer that produces no tool event by its startup deadline is stopped and reported as failed.

## Decision sources

`native_writer_session.rs::execute_with_disk_guard` already captures Codex JSON in the native log and polls the child. When starting a fresh session, use the portion from that attempt’s launch offset. Recognize complete Codex `item.started` and `item.completed` frames for command execution, function or tool calls, and MCP tool calls. The existing Codex reader recognizes command execution and `stall_probe.py` also recognizes tool and function calls. Step or turn starts, prose, malformed JSON and nested output strings supply no tool evidence.

## State and ownership

Start a monotonic 600-second deadline once the child is spawned. Read appended bytes incrementally and retain only a bounded partial frame. Process complete frames available on the current poll before comparing the deadline. Stop checking after the first tool event. The existing child-error path kills the owned process group and waits for the child before returning `no_tool_event`. The normal exit and disk-stop paths retain their precedence. The failure goes through the existing writer outcome path with exit 6.

## Call paths

- E1. Initial turn through `native_writer_host.rs::Host::execute` and `native_writer_session.rs::execute_with_disk_guard`. Both the native writer flow and batch write actions reach this boundary.

## Reuse

Use `events::Framer` and `events::event_object` for bounded framing and object recognition. Use the existing poll loop, child cleanup and writer error propagation. Move the existing inline tests to the file in the card under the same `tests` module so their selectors still match.

## Tests

- X1. E1, changed. cargo target pg-spawnd::native_writer_host::session::tests::native_turn_creates_cargo_target_before_starting_codex. Asserts B1's observable result. Extend the fake executable fixture, drive the real wait loop with a test clock, and use a bounded fixture shutdown as a backstop. Start-only output hits the deadline and the child is reaped. A split tool frame completed before the deadline allows a run to finish after it. A tool frame left by an older attempt never satisfies the current run.

## Non-goals

Proposed follow-up LE-FIRST-TOOL-DEADLINE-REVIEW-AND-OTHER-HARNESSES covers other launch paths and harness parsers. LE-FIRST-TOOL-DEADLINE-LEG-FAILOVER covers the fixed-order retry chain, configurable route budgets and per-leg timestamps. This packet covers the initial native Codex turn.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | With only start frames the live child is reaped and the initial turn fails with no_tool_event. An early complete tool frame allows it to finish. An older attempt’s tool frame gives no credit. | X1 |

Extend the checked-in test first and record its red and green results with the command in the card.

## Dispatch prerequisites

- Held at dispatch false

## Open questions

None.
