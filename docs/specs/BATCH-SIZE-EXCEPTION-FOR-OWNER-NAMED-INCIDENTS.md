# BATCH-SIZE-EXCEPTION-FOR-OWNER-NAMED-INCIDENTS

- plan_source. keeper item plangraph:BATCH-SIZE-EXCEPTION-FOR-OWNER-NAMED-INCIDENTS. Source digest SHA-256 f8b24deeb827f1b4811f32a4d548bafc5650fc84f843457c062733e27eeec365 (of the item's block in the writer brief).
- base commit. 91f6ece84f1b16457aff367514f3404ef5641f70
- card SHA-256. c2e33bd6eeebc2653b0d6fba06b03ca7cb9281bea9ea17246bfe987462df1de0
- tree SHA-256. 21c0b0502dabedcc7fdb0da8d73123d3e33cf53f752bd42ded3d15b81ba944b3
- evidence_after_deploy. After a real owner-named fix starts alone, `plangraph batch exceptions` on the host that ran it prints one row with its key and decision id.

## Dispatch prerequisites

- Item plangraph:CITED-DECISIONS-EXIST-ON-MAIN
- Held at dispatch false

## Objective

A writer for one P10 item that the owner names starts alone, through a typed exception checked against the decisions log, recorded and counted. The size rule stays for everything else.

## Decision sources

At the base `feeder/batch_admission.rs::check` requires 5 to 20 items and knows two short reasons, `fix-round:` and `no-related-ready-item`. The spawner passes the whole card, with `batch_reason`, to `plangraph batch admit`. Spec CITED-DECISIONS-EXIST-ON-MAIN adds the lookup of a row on the forge's main, archives included (`decisions.rs::row`, `PLANGRAPH_DECISIONS_REPO`). Admission runs before host placement, so it records nothing itself.

Decided:

1. The exception is `batch_reason: "owner_incident:D-<n>"` with exactly one key. No new card field, so no Python change.
2. It is admitted only when all hold: a row `| D-<n> |` is on main of the log; the third cell of that row begins with the grant `Owner-Batch-Exception: <qualified item key>`, and the whole word after the colon, up to a space or the cell's end, equals that key, so a mention, a denial or a grant for a longer key such as `<key>.2` grants nothing; the item's own stored priority in the Keeper snapshot is 10 or more. The prerequisite check still applies.
3. Refusals keep today's first words and add the cause: `batch_size: 1 items, 5 to 20 required; owner_incident: <no such decision | decision grants no exception to <key> | <key> is below P10 | decisions log unreadable>`.
4. **The run's own files are the record.** No second file and no new field, so a launch that never starts counts nothing. A Python spawner run has started when its `record.json` has a `pid`, set only once a leg has a process (not by a dry run, a refusal or a cancel before launch), and that record holds the card. A native writer run (`run_kind: native-codex`) has started when its record has `session_id`, set after a completed Codex turn; its card is in `native-request.json` beside the record.
5. `plangraph batch exceptions [--state DIR] [--json]` reads those files under `DIR/runs/*/` of this host, DIR being `--state`, else `PLANGRAPH_SPAWN_STATE`, else `plangraph` under the XDG state directory, as the spawner resolves it. It takes the started runs whose card's `batch_reason` begins with `owner_incident:` and prints their count and one row per distinct key and decision.
6. Not covered: a writer the Rust spawner `pg-spawnd` starts (it runs no batch admission and records only `card_hash`), and a native writer whose first turn never completed.

## State and ownership

The data repository owns the decision, the spawner its run records.

## Call paths

- E1. `plangraph batch admit` with an `owner_incident` card.
- E2. `plangraph batch exceptions`.

## Reuse

The log reader of `decisions.rs`, `check` and `roster` of `batch_admission.rs`, the run records and native request files of the spawner.

## Tests

- X1. E1, changed. cargo target plangraph-cli::feeder::batch_exception::tests::a_named_p10_item_is_admitted_alone. Asserts B1's admission with a granting row, an archived one included.
- X2. E1, changed. cargo target plangraph-cli::feeder::batch_exception::tests::a_missing_wrong_or_low_priority_row_is_refused_as_before. Asserts B2's four causes, two keys, a row that only mentions the key, one that denies it and one that grants a longer key.
- X3. E2, changed. cargo target plangraph-cli::feeder::batch_exception::tests::the_command_counts_the_started_exceptions. Asserts B3's rows from a nondefault state directory holding run folders saved from real runs of both paths, names and paths replaced: one row for two started runs of a key, none for a dry run, a cancel before launch, a refused spawner launch or a refused native writer.

## Non-goals

No change of the size limits, the feeder's batch forming or priorities, and no exception for review or research runs.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | One P10 key with a granting row is admitted. | X1 |
| B2 | E1 | No row, no grant for the key, below P10 or an unreadable log is refused. | X2 |
| B3 | E2 | The started exceptions are counted. | X3 |

The card's `check_cmd` passes. Live: `evidence_after_deploy`.
