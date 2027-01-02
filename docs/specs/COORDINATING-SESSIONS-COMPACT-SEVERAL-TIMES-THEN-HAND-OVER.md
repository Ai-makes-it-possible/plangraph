# COORDINATING-SESSIONS-COMPACT-SEVERAL-TIMES-THEN-HAND-OVER

- plan_source. Writer brief, item identification line SHA-256 e74ed1c5b1c8e896b31bb4fa2553bb82b9a3ce0df7e48d3be95c3bbc6d8dcbac
- base commit. 1731879a0c8e09a75f7607aa925a35ce92e5585f
- card SHA-256. ca8bd31a3f4c308834b47df922690785bde772a6f76bf440cb1201d66163b860
- tree SHA-256. a1788b99e0deb5b74397aa1ad20610c90d25c2ddc0ed5d9a6d929e21d1ac9559
- evidence_after_deploy. Verify both effective registrations, then compare cost and missed orders over 24 hours.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Coordinating sessions need to reread orders after compaction and hand over only at the configured limit.
Main's worker roles compact in place. The existing `compacting_roles` policy has no advisory reader.

## Decision sources

- The launcher supplies the exact role in `FLEET_SESSION_NAME` at `rust/pg-spawnd/src/session/launch_local.rs:293`.
- An object for this role in the supplied `ops/fleet-launch-policy.json` admits the event.
- Defaults are five compactions, 86400 seconds and `$HOME/.local/share/plangraph/handoffs/<role>/` for orders.
- The ready command resolves and quotes the guard script itself as in `tools/hooks/context_guard.py:364-367`.

## State and ownership

The first qualifying event publishes `started` once. Each main-session compact event appends one line
under the safe session ID. `told` records the last order and an order-only lock serializes delivery.
Age starts at the first observed event. Compaction appends run independently of the order lock.

## Call paths

- E1. Claude Code calls `pg-hook session-compaction --policy FILE` for SessionStart compact and PostToolUse.

## Reuse

Use the shared safe-name check, private directory and record helpers, and private order lock.

## Tests

- X1. E1, changed. cargo target session_compaction::fifth_compaction_orders_handoff_and_each_refreshes_orders. Asserts B1's fifth compaction orders handoff and each refreshes orders.
- X2. E1, changed. cargo target session_compaction::age_and_hourly_repeat_use_persisted_timestamps. Asserts B1's age and hourly repeat use persisted timestamps.
- X3. E1, changed. cargo target session_compaction::excluded_roles_and_unusable_policy_are_silent. Asserts B2's excluded roles and unusable policy are silent.
- X4. E1, changed. cargo target session_compaction::malformed_role_entry_has_one_generic_diagnostic. Asserts B2's malformed role entry has one generic diagnostic.
- X5. E1, changed. cargo target session_compaction::subagent_and_unsafe_session_events_are_silent. Asserts B2's subagent and unsafe session events are silent.
- X6. E1, changed. cargo target session_compaction::twenty_concurrent_compactions_keep_twenty_rows. Asserts B1's twenty concurrent compactions keep twenty rows.
- X7. E1, changed. cargo target session_compaction::concurrent_tool_calls_share_the_hourly_limit. Asserts B1's concurrent tool calls share the hourly limit.
- X8. E1, changed. cargo target session_compaction::unwritable_state_fails_open. Asserts B2's unwritable state fails open.

## Non-goals

The launcher, profile, guard, attendance, watchdog and pg-spawnd policy reader keep main's behavior.
Operator registration is a separate change. The hook reads policy and session records and prints paths to orders.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Compaction refreshes orders and the count or age limit produces the advisory. Tool-use repeats are hourly. | X1 X2 X6 X7 |
| B2 | E1 | Excluded input stays silent, and operational failures exit successfully with one diagnostic. | X3 X4 X5 X8 |
