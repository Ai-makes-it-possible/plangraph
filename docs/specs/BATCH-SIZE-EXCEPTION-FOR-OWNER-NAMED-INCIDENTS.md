# BATCH-SIZE-EXCEPTION-FOR-OWNER-NAMED-INCIDENTS

- plan_source. keeper item plangraph:BATCH-SIZE-EXCEPTION-FOR-OWNER-NAMED-INCIDENTS. Source digest SHA-256 f8b24deeb827f1b4811f32a4d548bafc5650fc84f843457c062733e27eeec365 (of the item's block in the writer brief).
- base commit. 91f6ece84f1b16457aff367514f3404ef5641f70
- card SHA-256. 96fd8726ab7b0730fdab1451b1237bea27cf132e8e4e3ccf913ab26f563d98a4
- tree SHA-256. 7b36ea9647ca6e138344254993e2ac2916d2582799080eaba8eda3ae6883b16d
- evidence_after_deploy. After a real owner-named fix starts alone, `plangraph batch exceptions` prints one row with its key and decision id.

## Dispatch prerequisites

- Item plangraph:CITED-DECISIONS-EXIST-ON-MAIN
- Held at dispatch false

## Objective

A writer for one P10 item that the owner names starts alone, through a typed exception checked against the decisions log, recorded and counted. The size rule stays for everything else.

## Decision sources

At the base `feeder/batch_admission.rs::check` requires 5 to 20 items and knows two short reasons, `fix-round:` and `no-related-ready-item`. The spawner passes the whole card, with `batch_reason`, to `plangraph batch admit`. Spec CITED-DECISIONS-EXIST-ON-MAIN adds the lookup of a row on the forge's main, archives included (`decisions.rs::row`, `PLANGRAPH_DECISIONS_REPO`). Admission runs before host placement, so it records nothing itself.

Decided:

1. The exception is `batch_reason: "owner_incident:D-<n>"` with exactly one key. No new card field, so no Python change.
2. It is admitted only when all hold: a row `| D-<n> |` is on main of the log; the third cell of that row begins with the grant `Owner-Batch-Exception: <qualified item key>`, the key ending there or before a `.` or a space, so a mention or a denial grants nothing; the item's own stored priority in the Keeper snapshot is 10 or more. The prerequisite check still applies.
3. Refusals keep today's first words and add the cause: `batch_size: 1 items, 5 to 20 required; owner_incident: <no such decision | decision grants no exception to <key> | <key> is below P10 | decisions log unreadable>`.
4. **The record is the run record.** Every run record keeps the card, which carries the reason; native writer records also get `batch_exception: {reason, decision}` through `publish_marker`. No second file is written, so a launch that never starts counts nothing and two admissions cannot write one record twice.
5. `plangraph batch exceptions [--state DIR] [--json]` reads `DIR/runs/*/record.json` of the launching host, DIR being `--state`, else `PLANGRAPH_SPAWN_STATE`, else `plangraph` under the XDG state directory, as the spawner resolves it. A record with a `refusal` or `dry_run` field did not start. It prints the count and one row per distinct key and decision.

## State and ownership

The data repository owns the decision, the spawner its run records.

## Call paths

- E1. `plangraph batch admit` with an `owner_incident` card.
- E2. `pg_spawnd::lane_guard::publish_marker`.
- E3. `plangraph batch exceptions`.

## Reuse

The log reader of `decisions.rs`, `check` and `roster` of `batch_admission.rs`, the run records of the spawner.

## Tests

- X1. E1, changed. cargo target plangraph-cli::feeder::batch_exception::tests::a_named_p10_item_is_admitted_alone. Asserts B1's admission with a granting row, an archived one included.
- X2. E1, changed. cargo target plangraph-cli::feeder::batch_exception::tests::a_missing_wrong_or_low_priority_row_is_refused_as_before. Asserts B2's four causes, two keys, a row that only mentions the key, one that denies it and one that grants a longer key.
- X3. E2, changed. cargo target pg-spawnd::lane_guard::tests::a_native_record_keeps_the_owner_exception. Asserts B3's field and its absence for other reasons.
- X4. E3, changed. cargo target plangraph-cli::feeder::batch_exception::tests::the_command_counts_the_recorded_exceptions. Asserts B4's rows from a nondefault state directory, one row for two runs of a key and none for a refused launch.

## Non-goals

No change of the size limits, the feeder's batch forming or priorities, and no exception for review or research runs.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | One P10 key with a granting row is admitted. | X1 |
| B2 | E1 | No row, no grant for the key, below P10 or an unreadable log is refused. | X2 |
| B3 | E2 | The native run record holds the exception. | X3 |
| B4 | E3 | The started exceptions are counted. | X4 |

The card's `check_cmd` passes. Live: `evidence_after_deploy`.
