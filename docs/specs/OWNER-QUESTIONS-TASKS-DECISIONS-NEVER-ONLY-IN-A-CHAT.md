# OWNER-QUESTIONS-TASKS-DECISIONS-NEVER-ONLY-IN-A-CHAT

- plan_source. keeper item plangraph:OWNER-QUESTIONS-TASKS-DECISIONS-NEVER-ONLY-IN-A-CHAT. Source digest SHA-256 8c0a8ea554da65b12d205f16cfe47df1ff27cef757472f683e3f4a5054b87594 (of the item's block in the writer brief).
- base commit. 91f6ece84f1b16457aff367514f3404ef5641f70
- card SHA-256. 7f1003d92e837cc8adcd589bf99c5fb1cf5f771b8f239aeb9413325cd550c8bd
- tree SHA-256. fdb14da9437a5f23fe433212919e0013e89c21adafb05176f3aef477f09afc95
- evidence_after_deploy. Seven days of `plangraph oversight inbox --role ROLE`, for each session role and the overseer, each headed `RUNNER OK`, show for check `owner.unasked` either no finding after each hourly pass or each case with its repair.

## Dispatch prerequisites

- Held at dispatch false

## Objective

A question, task or decision of the owner that stands only in a chat, state file or handoff is in the plan within the hour.

## Decision sources

What stands: the decision block of a question (`ui/src/model/decisionParts.ts`), the guide form of a task (`ui/src/model/guide.ts`), answers saved from the page (`owner_web/store.rs`), the Keeper verbs `create_items` (atomic, refuses an existing key, `store_create.py::_create`) and `answer` (router only, `store_answer.py::_answer`), the handoff form check (`handoff_form.rs`), the session readers of `oversight/checks/sessions/local.rs`, the Stop hook pattern of `pg-hook/src/lesson_gate.rs`. No command files a question, and nothing checks a chat. Who asked, who may acknowledge and the replies follow the question contract of OWNER-ANSWER-REACHES-THE-AGENT-BY-ITSELF.

Decided:

1. **One detector.** `rust/worker-core/src/owner_asks.rs::find(text)` (a `pub mod`) returns `question` or `hand step` findings with an excerpt. It skips code fences, block quotes and quoted text. Question: a sentence ending in `?` that holds `you`, `shall I`, `should I`, `may I` or `which`. Hand step: `please` plus one of `run, type, click, open, paste, restart, install, approve, sign, log in`, or `you` + `need to|have to|must|should|can` + one of these verbs. A finding is cleared when its paragraph holds an item key (`project:KEY` or `Q-...`); the hourly check also requires that key to be open in the snapshot. This is a text rule on purpose: the item asks for it; it only asks a session to file, and never decides state.
2. **Question form** (`skills/keeper-item/references/question-form.md`, new; there is no earlier copy in the repository). Line 1 `# title`; `Project:`, `Kind: question|task` and, where the project has phases, `Phase:` (the item's `track`); description. A question has the block `Decision parts:` with `Ref:`, and `Recommended:` or `No default:`; then `## Options` with lines `- id: label | consequence` (two to the Keeper's maximum), and optional `Default:`, `Deadline:`, `Blocks:`. A task has `Ref:`, numbered steps with commands in backticks, one sentence `It takes N minutes.` and one `It worked when ...`.
3. **`plangraph owner ask FILE`** prints every missing part at once and writes nothing then. The asker is the caller's Keeper principal (`whoami`), written as `Asked by: <principal>`. It first looks for an open owner item with the same `Ref:` line. The new item's key is `<project>:OWNER-Q-<16 hex of SHA-256 of Ref>`, so of two concurrent calls `create_items` admits one. On an existing key the command reads the item: open and same asker prints the key; another asker is refused, naming that asker and key, and the item stays theirs; closed is refused `already answered`. A caller who may not create (a worker) gets the Keeper's refusal.
4. **`plangraph owner decided --session ID --words FILE (--key KEY | --project P) [--decision D-NNNN]`.** The words must occur, after joining white space, in one human turn of that session's transcript (not a tool result, not a relayed message), else it refuses. It creates one item of kind `decision` with `Why:` and `How:` lines holding words, time, session, `Answers: KEY` and the D-id when given; its key comes from session and words, so a repeat creates nothing. Its `track` is that of the `--key` item, else `UPKEEP`, the holding phase of ITEMS-STAND-IN-LOGICAL-GROUPS. It never calls `answer`, which needs the router and a decision row whose `Closes:` names the item: the router closes the question as today.
5. **Stop hook** `pg-hook owner-ask-stop`, registered for `Stop` in `.claude/settings.json` in the guarded form of the other entries: reads the last assistant message of the transcript. With a finding it exits 2 and names the excerpt and the two commands. It also does so when the last human turn answered an asking assistant message and no `plangraph owner decided` call without an error result follows (the hourly check judges by the record). With `stop_hook_active` true it exits 0, so a session is sent back once. Any read fault exits 0 and names the fault.
6. **Handoff.** `handoff_form::check_text` refuses a line of `## Open for the owner` other than `- none` that holds no key. The router's card checker is outside this repository and is not changed.
7. **Hourly.** A new oversight check `owner.unasked` (`period = 3600`, `hosts = ["all"]`) reads for each live session every turn since the byte offset it kept (first sight: the last 256 KiB), and the `handoff` and `card` files of its launch record, whole. So a question followed by a closing message is still found. Found are an asking or hand-step paragraph without a key and an answered question (rule 5), each only while no Keeper record matches it: for the first an owner item whose description holds the finding's excerpt (the finding says to quote it there), for an answer a decision item of that session whose words stand in the answering turn. The same test finds and clears, so a refused command or an unrelated item changes nothing, before or after the first pass. One from a file stays until the line holds a key. An unreadable transcript or file is itself a finding, never a zero. Each finding goes to that session's role; one still there after 7200 s goes to the overseer. `Session` (`sessions.rs`) gains the three paths, filled by `sessions/local.rs`. PIPELINE-PRODUCTION-CHECK-EVERY-HOUR is not built, so this is its own check row.
8. **The rule**, one sentence: "A question, task or decision for the owner is filed with `plangraph owner ask` or `plangraph owner decided`; it never stays only in a chat, state file or handoff." It goes into `AGENTS.md`, the keeper-item and fleet-handoff skills and `role_header::compose`.

## State and ownership

The commands write only through Keeper verbs under the caller's principal. The hook writes nothing. The check keeps the offset and each open finding with `first_seen` in its checkpoint.

## Call paths

- E1. `plangraph owner ask` and `owner decided` (`owner_web/mod.rs::command`, new module `owner_web/ask.rs`).
- E2. `pg-hook owner-ask-stop` (`pg-hook/src/main.rs`), registered in `.claude/settings.json`.
- E3. `plangraph handoff-form check`.
- E4. `plangraph oversight run --check owner.unasked`.
- E5. `role_header::compose`, used by `session/mod.rs:481` and `native_writer.rs:523`.

## Reuse

`fleet_msg::endpoint::Keeper` for the verbs, `oversight/checks/sessions/local.rs::read` for live sessions, `decisionParts` and `guide` forms as they are. No second store, no new table.

## Tests

`rust/worker-core/tests/data/owner_asks.jsonl` holds real December messages from session transcripts with names, hosts and paths replaced: at least 20 questions without a key, 20 handoff entries without a key, 20 answers without a record and 20 normal messages. If the writer's computer holds fewer, the report says how many of each it found.

- X1. E2, changed. cargo target pg-worker-core::owner_asks::the_december_messages_are_found_and_normal_ones_are_not. Asserts B1's verdict on every fixture row.
- X2. E1, changed. cargo target plangraph-cli::owner_ask::a_form_with_missing_parts_names_all_and_writes_nothing. Asserts B2's refusal.
- X3. E1, changed. cargo target plangraph-cli::owner_ask::an_open_question_with_the_same_reference_is_returned. Asserts B2's one item and `Asked by:` line after two concurrent calls, and the refusal of a second asker.
- X4. E1, changed. cargo target plangraph-cli::owner_ask::words_that_no_human_turn_holds_are_refused. Asserts B3's refusal.
- X5. E1, changed. cargo target plangraph-cli::owner_ask::decided_files_one_record_and_leaves_the_question_open. Asserts B3's item with words, time, session and `Answers:`, one after a repeat, and no `answer` call.
- X6. E2, changed. cargo target pg-hook::owner_ask_stop::a_session_is_sent_back_once. Asserts B1's exit 2, then 0 with `stop_hook_active`, by running the command registered in `.claude/settings.json` with the built binary at its path.
- X7. E3, changed. cargo target plangraph-cli::handoff_form::tests::an_open_owner_entry_without_a_key_is_refused. Asserts B4's reason line.
- X8. E4, changed. cargo target plangraph-cli::oversight::checks::owner_unasked::tests::a_finding_goes_to_the_session_then_after_two_hours_to_the_overseer. Asserts B5's routing, a question followed by a closing message, a refused and an unrelated `owner decided` call before the first pass that still leave the finding, the matching record that prevents or clears it, and an unreadable transcript.
- X9. E5, changed. cargo target pg-spawnd::role_header::tests::every_pack_carries_the_owner_rule. Asserts B6's sentence.

## Non-goals

No page change, no change of the answer path, no change of the Python spawner, no model call to judge a message.

## Later

Closing the question from `owner decided`. Finding a decision the owner gave without a question before it: a text rule cannot tell it from talk.

## Open for the implementer

Whether Codex transcripts are read by the same turn reader. Default: Claude transcripts only; a Codex session is reported unreadable.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E2 | An unfiled question, hand step or answer sends the session back once. | X1 X6 |
| B2 | E1 | A complete form becomes one item and prints its key. | X2 X3 |
| B3 | E1 | The owner's words are stored only when a human turn holds them. | X4 X5 |
| B4 | E3 | A handoff with an open entry without key is refused. | X7 |
| B5 | E4 | The hourly check reports each unfiled case. | X8 |
| B6 | E5 | Every writer pack carries the rule. | X9 |

The card's `check_cmd` passes. Live: `evidence_after_deploy`.
