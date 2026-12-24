# LE-NATIVE-WRITER-RUN-ENDS-FAILED-ON-A-COMMIT-GATE-HIT-AFTER-ITS-FIX-TURNS

- plan_source. Keeper item plangraph:LE-NATIVE-WRITER-RUN-ENDS-FAILED-ON-A-COMMIT-GATE-HIT-AFTER-ITS-FIX-TURNS as given in the spec brief; SHA-256 of its title line 4a984b9de6052c70a5122cacb630729e90c50e03ed520c60b7f7f715f0b62b1e.
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. 55c59a8fe335cb44dcf69b0e7c433b55d800430d2e14391dc62334e6e33719c5
- tree SHA-256. f0c3761ebba6219070e0e5215df565fc91ca0bc322adacee7e5e6bc3cd9f6345
- evidence_after_deploy. None; the record field is proved by the tests. The next failed native run shows it in its record.json.

## Dispatch prerequisites

- Held at dispatch false

## Objective

The run record of a native writer that the supervisor runs (`native-writer`, `resume`, `writer-resume`) keeps, for every check failure it met, the failing lines and the turn that was told about them.

## Decision sources

What the item asks and already stands on the base:

- The fix-turn prompt carries the failure text verbatim: `rust/pg-spawnd/src/native_writer_flow.rs::writer_attempt` ("The pre-review gates failed on", "The fast checks failed on").
- A failed run is resumable from its head: `rust/pg-spawnd/src/native_writer_commands.rs::reopen` accepts status `failed` with a session, a worktree and `final_head` (`pg-spawnd resume RUN_ID --prompt-file PATH`, `docs/native-codex-writer.md`).

Missing: the record keeps only the last failure (`pre_review_gate_failure`, `fast_checks.output`), so earlier turns cannot be read.

Decided:

- New record field `check_failures`, an array. One entry per failure: `{"head", "gate": "pre-review" | "fast-checks" | "push", "turn", "lines"}`.
- `turn` is the index in `writer_turns` of the turn that was started with this text, or null when the run ended on it.
- `lines` is the failure text, at most 4096 bytes: whole when it fits, else its first 1024 bytes and its last 2900 bytes joined by one line that names the cut byte count. Cut on character boundaries.
- The array keeps the newest 12 entries. It is not in `RESUME_REOPEN_FIELDS`, so a resumed run keeps it.

## State and ownership

`check_failures` is written by the writer process that owns the record, saved with `driver.save` before the fix turn starts (turn index = current length of `writer_turns`) and before an error return.

## Call paths

- E1. `writer_attempt` and `run_checked_head`: every place that resumes on or returns a gate, fast-check or push failure, among them the return of `run_checked_head` when the check command succeeds without a green stamp.

## Reuse

One helper in `native_writer_flow.rs`, `note_check_failure(record, head, gate, turn, failure)`, called from those places. Keep the prompts, the counters `FAST_CHECK_FIXES` and `PUSH_FIXES` and the exit codes as they are.

## Tests

In `rust/pg-spawnd/src/native_writer_tests.rs`. The `Fake` driver in `native_writer_test_driver.rs` gets a field for the failure text it returns.

- X1. E1, changed. cargo target native_writer::tests::a_failed_run_records_the_failing_lines_of_each_turn. Asserts B1's record: with a gate that keeps failing with a commit and trailer line, `check_failures` holds that line once per failure, the fed turns have an index and the last entry has null.
- X2. E1, changed. cargo target native_writer::tests::a_long_check_failure_is_cut_to_its_first_and_last_lines. Asserts B2's bound on a failure of 1 MB.
- X3. E1, preserved. cargo target native_writer::tests::batch_driver_resumes_on_fast_check_failure_then_fails. Asserts B3's prompt text and exit code.
- X4. E1, changed. cargo target native_writer::tests::fast_check_and_push_failures_are_recorded. Asserts B1's entry with its `gate` and `turn` for a failed fast check, for a check that succeeds without a green stamp and for a refused push.
- X5. E1, changed. cargo target native_writer::tests::a_resumed_run_keeps_the_newest_twelve_failures. Asserts B2's array: a record with 12 entries, passed through `clear_ended` with `RESUME_REOPEN_FIELDS` and with `SAVED_REOPEN_FIELDS`, then failing once more, holds the newest 11 old entries and the new one.

## Non-goals

No new resume command and no automatic restart. No change to the gates, to their retry counts or to the prompts. `pg-spawnd batch-steps` runs its own turns and is not changed.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The record names the failing lines per failure and per turn. | X1 X4 |
| B2 | E1 | One entry holds at most 4096 bytes, the array at most 12 entries, and a resumed run keeps them. | X2 X5 |
| B3 | E1 | The fix turn gets the failure verbatim and the run ends as before. | X3 |
