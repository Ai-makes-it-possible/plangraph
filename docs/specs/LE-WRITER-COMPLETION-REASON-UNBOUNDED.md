# LE-WRITER-COMPLETION-REASON-UNBOUNDED

- plan_source. Keeper item plangraph:LE-WRITER-COMPLETION-REASON-UNBOUNDED as given in the spec brief, D-7042 D-7047 D-7105; SHA-256 of its title line ef376ffe560fbbc780d38359b02de027b8ed4e6c41e44a4d18e77c3c76ff246d.
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. 823eaed6f81d9fdd8ce067ba0fa094f8871f616387e5fad8bfbce9b480a02b46
- tree SHA-256. a93d01948738cef5168a7074ac74c6db6c0ffd555fad3172287d6674c1a50bd8
- evidence_after_deploy. 24 hours after the merge, `find STATE_DIR/runs -name record.json -size +1M -newer MARKER`, with MARKER touched at deploy, prints nothing on each worker host.

## Dispatch prerequisites

- Held at dispatch false

## Objective

No failure text makes a run record large; the full text is kept in a file beside it.

## Decision sources

What stands on the base: every Rust writer of a record goes through `rust/worker-core/src/run/lifecycle.rs::publish_snapshot`, which writes the text as it is, to the record and to its journal row. A native writer puts a whole gate output into `reason` and into three other fields. The Python spawner builds `completion` from the record's `reason`, so a bounded `reason` bounds the copy.

Decided:

- `publish_snapshot` bounds a clone of the record first. Fields: `reason`, `error`, `completion.reason`, `fast_checks.output`, `pre_review_gate_failure.output`, `head_gate.diagnostic`. Nothing else is touched.
- A string of more than 4096 bytes is written whole to `<run directory>/<field path with dots>.log` (mode private), and the record holds its first 1024 bytes, the line `[N bytes cut; full text in <file name>]` and its last 2900 bytes, cut on character boundaries. A later short value leaves the file.
- The head is kept so that prefix checks on `reason` still hold; the tail keeps the named red tests of a fast check.
- If the log file cannot be written the record is still published bounded and the marker says `full text not saved`.
- The writer process keeps the full text in memory, so the fix turn gets it unchanged.

## State and ownership

The publisher of a record owns its log files in the run directory.

## Call paths

- E1. `lifecycle.rs::publish_snapshot`, reached by `publish` and `publish_recovered`.

## Reuse

New `rust/worker-core/src/run/record_bounds.rs` with `atomic_write_private`. `LE-NATIVE-WRITER-RUN-ENDS-FAILED-ON-A-COMMIT-GATE-HIT-AFTER-ITS-FIX-TURNS` cuts its `check_failures` entries to the same shape; whichever lands second uses the one function.

## Tests

In `record_bounds.rs`, publishing into a temporary state directory.

- X1. E1, changed. cargo target run::record_bounds::tests::a_ten_megabyte_failure_publishes_a_small_record_that_names_its_log. Asserts B1's size under 64 KiB with all six fields at 10 MB, the marker in `reason` and the full text in `reason.log`.
- X2. E1, preserved. cargo target run::record_bounds::tests::short_text_is_published_unchanged_without_a_log. Asserts B2's equal record and no new file.

## Non-goals

No rewrite of records already on disk (`LE-SPAWND-ONE-OVERSIZE-RUN-RECORD-BLOCKS-THE-LANE` reads them). No change to Python writers, prompts or review texts.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A run failing with 10 MB of text has a record under 64 KiB whose reason names the log with the full text. | X1 |
| B2 | E1 | Short text is stored as before. | X2 |
