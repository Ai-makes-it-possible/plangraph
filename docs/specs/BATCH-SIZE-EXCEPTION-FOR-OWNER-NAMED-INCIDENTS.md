# BATCH-SIZE-EXCEPTION-FOR-OWNER-NAMED-INCIDENTS

- plan_source. keeper item plangraph:BATCH-SIZE-EXCEPTION-FOR-OWNER-NAMED-INCIDENTS. Source digest SHA-256 f8b24deeb827f1b4811f32a4d548bafc5650fc84f843457c062733e27eeec365 (of the item's block in the writer brief).
- base commit. 91f6ece84f1b16457aff367514f3404ef5641f70
- card SHA-256. 363ea9c02af538a0273b23ca646d3d9d089e8d8b8635201eb951c94d4a3d088b
- tree SHA-256. 1a2fcf7e6e8701c4e1733d3622924888a55e96ef2dda2adcd7b195d48aad4fde
- evidence_after_deploy. After a real owner-named fix starts alone, `plangraph batch exceptions` prints one row with its key and decision id.

## Dispatch prerequisites

- Item plangraph:CITED-DECISIONS-EXIST-ON-MAIN
- Held at dispatch false

## Objective

A writer for one P10 item that the owner names starts alone, through a typed exception checked against the decisions log, recorded and counted. The size rule stays for everything else.

## Decision sources

At the base `feeder/batch_admission.rs::check` requires 5 to 20 items and knows two short reasons, `fix-round:` and `no-related-ready-item`. The spawner passes the whole card, with `batch_reason`, to `plangraph batch admit`. Spec CITED-DECISIONS-EXIST-ON-MAIN adds the reader of the log at the forge's main (`decisions.rs`, `PLANGRAPH_DECISIONS_REPO`).

Decided:

1. The exception is `batch_reason: "owner_incident:D-<n>"` with exactly one key. No new card field, so no Python change.
2. It is admitted only when all hold: a row `| D-<n> |` is on main of the log; that row names the qualified item key as a whole word; the item's own stored priority in the Keeper snapshot is 10 or more. The prerequisite check still applies.
3. Refusals keep today's first words and add the cause: `batch_size: 1 items, 5 to 20 required; owner_incident: <no such decision | decision does not name <key> | <key> is below P10 | decisions log unreadable>`.
4. **Record.** An admitted exception appends one line `{ts, key, decision}` to `batch-exceptions.jsonl` in the spawner state directory, once per key and decision. If the line cannot be written, the launch is refused. Native writer run records get `batch_exception: {reason, decision}` through `publish_marker`; the other run records already keep the card, which carries the reason.
5. `plangraph batch exceptions [--json]` prints the count and the rows.

## State and ownership

The data repository owns the decision. The admission command owns the exception file in the spawner state of the launching host.

## Call paths

- E1. `plangraph batch admit` with an `owner_incident` card.
- E2. `pg_spawnd::lane_guard::publish_marker`.
- E3. `plangraph batch exceptions`.

## Reuse

The log reader of `decisions.rs`, `check` and `roster` of `batch_admission.rs`, `review::resolve_state_dir` order with `PLANGRAPH_SPAWN_STATE` first.

## Tests

- X1. E1, changed. cargo target plangraph-cli::feeder::batch_exception::tests::a_named_p10_item_is_admitted_alone_and_recorded. Asserts B1's admission and one line after two admissions.
- X2. E1, changed. cargo target plangraph-cli::feeder::batch_exception::tests::a_missing_wrong_or_low_priority_row_is_refused_as_before. Asserts B2's four causes, two keys, and no line written.
- X3. E2, changed. cargo target pg-spawnd::lane_guard::tests::a_native_record_keeps_the_owner_exception. Asserts B3's field and its absence for other reasons.
- X4. E3, changed. cargo target plangraph-cli::feeder::batch_exception::tests::the_command_counts_the_recorded_exceptions. Asserts B4's count and rows.

## Non-goals

No change of the size limits, the feeder's batch forming or priorities, and no exception for review or research runs.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | One named P10 key with a row is admitted and recorded. | X1 |
| B2 | E1 | No row, another key's row, below P10 or an unreadable log is refused. | X2 |
| B3 | E2 | The native run record holds the exception. | X3 |
| B4 | E3 | The exceptions are counted. | X4 |

The card's `check_cmd` passes. Live: `evidence_after_deploy`.
