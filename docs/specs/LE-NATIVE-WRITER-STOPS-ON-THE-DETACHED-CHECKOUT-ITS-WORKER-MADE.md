# LE-NATIVE-WRITER-STOPS-ON-THE-DETACHED-CHECKOUT-ITS-WORKER-MADE

- plan_source. Keeper item plangraph:LE-NATIVE-WRITER-STOPS-ON-THE-DETACHED-CHECKOUT-ITS-WORKER-MADE as given in the spec brief; SHA-256 of its title line da3c8bc46296760c8bfb5bf3df1bcbe4ab9932e242d766fb1e0ba9fa559d7549.
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. 0127cafaef16a6ae2df9c699412028c22c05a28c7dd729350fbea766d7db00e0
- tree SHA-256. 01c61d6d02aa6549288e4d687651197f8dbc78897306be4077384311113c5173
- evidence_after_deploy. One native-codex run at effort high commits on its detached worktree: `plangraph-spawn status RUN_ID --verbose` on its host shows `base_sha`, a different `final_head` and no `writer_blocked`. Run id and final head go into the close evidence.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Every native writer that the supervisor runs (`native-writer`, `resume`, `writer-resume`) is told that its detached checkout is intended, and a writer that stops to ask gets an answer instead of the same brief.

## Decision sources

What stands on the base:

- A single-item feeder brief has one line about the detached head (`rust/plangraph-cli/src/feeder/launch_text.rs::batch_brief`). Batch briefs and hand launches have none.
- A feeder writer can report missing Keeper input as a structured reply that ends `blocked_no_diff` (`rust/pg-spawnd/src/native_writer_blocked.rs::reply`). That stays as it is and is checked first.

Decided:

- `native_writer_blocked.rs::prompt` appends this paragraph to the prompt of every such run, feeder or not: "Checkout: this worktree is on a detached HEAD on purpose; the worker made it. Commit on that detached HEAD. The worker publishes your accepted head; push nothing. Create no branch, switch to none and add no worktree: only commits on this HEAD are seen. No one reads questions during the run." It names no commit SHA, so a relaunch on a fresh base sends the same prompt. The existing feeder paragraph follows it unchanged.
- A final message is a blocker when, after leading spaces and the characters `* _ # > \`` are stripped, it starts with `blocked` in any letter case.
- Answers to a blocker, by words found in the message in any letter case; every matching line is sent:
  - `detached`: "The detached HEAD is intended. Commit on it."
  - `lane`, `branch` or `push`: "The worker creates the lane ref and pushes your head. You need no branch."
  - `authorize`, `authorise` or `permission`: "Your brief is your whole authorization and no one can widen it. Do what its files allow, commit, and name what is left in your final message."
  - no match: "No one can answer. Decide within your brief and commit."
- A turn without a commit beyond the previous head, whose final message is a blocker, is resumed with those lines and the quoted message. If a later turn of the same process also ends without a commit and with a blocker, the run ends exit 7, `terminal_outcome` `writer_blocked`, reason `writer_blocked: <first line of the message, at most 200 bytes>`, and the record field `writer_blocked` = `{"head", "message"}` with the message cut to 4096 bytes. It never ends `no_commit`.
- A turn without a commit and without a blocker keeps today's text, which starts "No commit yet", followed by the quoted last message when there is one. The limit `NO_COMMIT_RESUMES` is unchanged.
- The blocker rule runs before the batch continuation check, so a batch writer is answered too and does not end "batch incomplete". A `BLOCKED` line in the status file of a turn that committed ends as it does today.

## State and ownership

The writer process that owns the run record writes `writer_blocked`. `clear_ended` removes it on resume. The count of answered blockers lives in the process, not in the record. The final message is read from the run's `native.log`.

## Call paths

- E1. `native_writer_blocked.rs::prompt`: the first prompt of a run.
- E2. `native_writer_flow.rs::writer_attempt`: the end of a turn without a commit.
- E3. `native_writer_session.rs`: reading the final message of the last turn from `native.log`.

## Reuse

- A `Driver::last_message` method with default `Ok(None)`; the host implementation calls a new `native_writer_session.rs::last_agent_message(log_path)`. It reads at most the last 1 MiB of the log and returns the `text` of the last `item.completed` event of type `agent_message` after the last `thread.started` or `turn.started` line. When the bytes read hold no such line, all of them belong to the last turn. `native_writer_host.rs` is near the file size limit: add only the delegation there.
- Quote the message with `native_writer_prompt.rs::quote("LAST MESSAGE", ..)`.

## Tests

The `Fake` driver in `native_writer_test_driver.rs` gets one final message per turn. Flow tests go into `rust/pg-spawnd/src/native_writer_idle_tests.rs`.

- X1. E1, changed. cargo target native_writer::tests::idle::every_native_brief_states_the_detached_checkout. Asserts B1's paragraph in the first prompt of a run without a push ref and of a feeder run.
- X2. E2, changed. cargo target native_writer::tests::idle::a_blocked_message_about_the_detached_head_is_answered. Asserts B2's answer and the quoted message in the second prompt.
- X3. E2, changed. cargo target native_writer::tests::idle::a_batch_writer_that_asks_for_files_is_answered_and_commits. Asserts B2's answer for an authorization question in a batch brief and exit 0 after the next turn commits.
- X4. E3, changed. cargo target native_writer_host::session::tests::the_last_message_is_the_last_agent_message_of_the_last_turn. Asserts B4's text from a fixture log with two turns, none when the last turn has no message, and none for a message that lies before the last 1 MiB of a longer log.
- X6. E2, changed. cargo target native_writer::tests::idle::a_repeated_blocker_ends_writer_blocked. Asserts B3's end state, reason and record field, cut for a first line over 200 bytes and a message over 4096 bytes, with no review and no push.
- X5. E2, preserved. cargo target native_writer::tests::idle::a_writer_that_never_commits_fails_without_running_a_gate. Asserts B5's `no_commit` end.

## Non-goals

`pg-spawnd batch-steps` runs its own turns (`native_batch_steps_actions.rs`) and is not changed. No change to the feeder, to the Claude writer brief, to the structured `blocked_no_diff` reply or to the cargo lease and target handling. A commit made in another worktree is prevented by the paragraph, not searched for.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The rendered prompt of a supervisor run says the checkout is detached on purpose and where to commit. | X1 |
| B2 | E2 | A blocker gets the matching answer and the quoted message, not the brief again. | X2 X3 |
| B3 | E2 | A repeated blocker ends `writer_blocked` with the message in the record. | X6 |
| B4 | E3 | The final message of the last turn is read, bounded. | X4 |
| B5 | E2 | A silent writer that never commits still ends `no_commit`. | X5 |
