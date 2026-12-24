# LE-SPAWNER-SESSION-LIST-MISSES-FLEET-SESSIONS

- plan_source. Keeper item plangraph:LE-SPAWNER-SESSION-LIST-MISSES-FLEET-SESSIONS as given in the spec brief, D-158 D-5896 D-5905 D-5923; SHA-256 of its title line ef520bd4c4621f1261754248ee6a5ce23825f7fc7a9b75fe138eb17e82085a02.
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. 9022f87124b29763f37291e0307611057507ee9264af12bd070313c7b6fdba82
- tree SHA-256. a81a2e9d81acb446441df70cb17e025c5f0f182c7a4b578161db6caa98317a80
- evidence_after_deploy. On a worker host, one `plangraph_session_list` call to the `pg-spawnd` MCP server names a session that was started with fleet-launch.

## Dispatch prerequisites

- Held at dispatch false

## Objective

The Rust server lists fleet sessions and refuses to relaunch one with the way to recycle it.

## Decision sources

What stands on the base: the five session tools run in the Python server (`src/plangraph/spawner/session_tools.py`, the server in `.mcp.json`) and know only the records that server wrote. `pg-spawnd` answers each of them with `not implemented in pg-spawnd yet (R9)`. fleet-launch is Rust and writes `launch/sessions/NAME.json` in the routing state directory.

Decided:

- One owner of recycling a fleet session: the router with fleet-launch. The spawner does not relaunch it (D-158).
- The behaviour is built in `pg-spawnd` only. No Python changes (D-7207).
- `plangraph_session_list` returns one row per record of the spawner's `sessions/` directory and one per launch snapshot whose job the roster shows as live: `name`, `id`, `cwd`, `context_tokens`, `context_pct` (of `launched_caps.hard`, else 300000), `state`, `ready`, `source` (`spawner` or `fleet`). A name in both is listed once as `fleet`. A roster that cannot be read is a tool error that names it, never a list without the fleet rows. An unreadable transcript gives `context_tokens` and `context_pct` as null, not 0.
- `plangraph_session_relaunch` of a name with a launch snapshot returns a tool error: `NAME is a fleet session; agents do not recycle it (D-158). Send the router your handoff path; it runs: fleet-launch ROLE CWD MODEL EFFORT PROMPT_FILE --handoff HANDOFF --respawn --session NAME`, filled from the snapshot of NAME and the call; without `--session` the launcher cannot tell two sessions of one role apart. A new `pg_spawnd::session::respawn_command` builds it, beside the parser that reads it.
- Every other relaunch, and the other three tools, keep the `not implemented` answer. The test that uses `plangraph_session_list` as its example of that answer uses `plangraph_session_stop`.

Open point (owner): the server in use today is the Python one, so this is live only when the MCP server is switched to `pg-spawnd`. Options: (a) accept that, default, and build this; (b) also grant a D-id for a few Python lines so the Python `relaunch` returns the same refusal today.

## State and ownership

fleet-launch owns the launch snapshots; the new module only reads them and the roster.

## Call paths

- E1. `tools.rs::dispatch`, the arm for `plangraph_session_list`.
- E2. `tools.rs::dispatch`, the arm for `plangraph_session_relaunch`.

## Reuse

The launch snapshots, the roster and context-token reading of `session/restart/context_watch/machine.rs`, exported as far as needed.

## Tests

- X1. E1, changed. cargo target fleet_sessions::tests::session_list_names_a_live_fleet_session_with_its_context. Asserts B1's row from a fixture snapshot, roster and transcript, null context fields for an unreadable transcript, and a tool error for an unreadable roster.
- X2. E2, changed. cargo target fleet_sessions::tests::relaunch_of_a_fleet_session_names_the_router_and_the_command. Asserts B2's refusal text.
- X3. E2, preserved. cargo target tools::tests::not_implemented_is_tool_error_naming_r6a_3. Asserts B3's unchanged answer for a tool that is still missing.
- X4. E2, changed. cargo target session::tests::the_respawn_command_selects_the_requested_session_of_two. Asserts B2's selection: of two snapshots of one role the command built for the first, read by `Arguments::parse`, names that session with `--session` and carries its working directory.

## Non-goals

No launch, stop or mark-ready in Rust, no switch of the MCP server, no change to fleet-launch or the Python tools.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The list shows a live fleet session with its context tokens. | X1 |
| B2 | E2 | Relaunch of a fleet session name is refused and names the router and the fleet-launch command for that session. | X2 X4 |
| B3 | E2 | Tools that are not built still say so. | X3 |
