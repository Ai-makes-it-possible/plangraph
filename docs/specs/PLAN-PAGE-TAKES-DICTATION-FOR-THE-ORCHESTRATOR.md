# PLAN-PAGE-TAKES-DICTATION-FOR-THE-ORCHESTRATOR

- plan_source. keeper item plangraph:PLAN-PAGE-TAKES-DICTATION-FOR-THE-ORCHESTRATOR. Source digest SHA-256 d6cbee3339e0cca993749c6d972089ae1b0769f9f6c13986df5b4c0c87e9b7be (of the item's block in the writer brief).
- base commit. 91f6ece84f1b16457aff367514f3404ef5641f70
- card SHA-256. 6fb4cb0dda48d075e44f07e0edc45ecb6da87a6da37f097d08392c2a4360cf8b
- tree SHA-256. cda8191d0073b6a4ae43fa1ec2e77db80d3923811befa3ab1ad0b801faf591da
- evidence_after_deploy. The owner dictates one sentence on the phone, corrects it and sends it; `plangraph owner instructions` shows it with login and time, and the orchestrator's reply appears under it on the page.

## Dispatch prerequisites

- Item plangraph:OWNER-ANSWER-REACHES-THE-AGENT-BY-ITSELF
- Held at dispatch true

## Objective

The owner speaks or types one instruction on the plan page, corrects it, sends it, and the orchestrator reads it and answers on the same page.

## Decision sources

The dispatch hold is the item's own condition: it is later work, to start when closing, reviews and starts of writers run without a session (D-7711, answer 12). The overseer lifts it. At the base: the page writes only answers, order and undo (`owner_web/requests.rs`), a request body is at most 8 KiB and must be JSON (`serve.rs`), and no route takes audio. The speech service at home already exists and is not part of this repository.

Decided:

1. **One control** in the page header, owner only: a button opens a sheet with one text field, a microphone, Send and the last 20 instructions with their replies. No second page.
2. **Speech to text.** The page records at most 120 seconds with `MediaRecorder` and sends the audio to `POST /next/api/transcribe` (`audio/webm`, `audio/mp4` or `audio/ogg`, at most 10 MiB, with the same session and same-origin checks as for a write). The service forwards it to the speech service and returns `{text}`, which is put into the field. Audio and text are stored nowhere by this route. One transcription at a time, 60 seconds at most. Without `speech_url` typing still works.
3. **Send is the confirmation.** `POST /next/api/instruction` `{request_id, text}` stores one row the way answers are stored: `trace_id` `owner-instruction`, kind `instruction`, body `v, kind, login, at, source, text`, to the principal of the new key `orchestrator` (default `default_receiver`). A repeat of the same `request_id` finds the row. The text is at most 2,000 characters and 3,800 bytes as the Keeper counts them (`store.rs::body_bytes`: a non-ASCII character is 6 per UTF-16 unit, a quote, backslash or newline 2). The page applies both limits, shows the characters too many and disables Send; the service applies them and `check_length`, with 422.
4. **Delivery** is that of OWNER-ANSWER-REACHES-THE-AGENT-BY-ITSELF: its thread also appends a line for each unacknowledged instruction that the orchestrator's events file lacks, at the next 30 second run, `urgent` true. The stored row and the file are the only state, so a stop after the Keeper commit is made up at the next run. The line holds `seq` and the command to read it, never the text; `pass run` prints it while the instruction is unacknowledged.
5. **The orchestrator** reads with `plangraph owner instructions [--since SEQ] [--take SEQ] [--json]` and answers with `plangraph owner reply SEQ --text T`, both under the caller's own profile and with no config. A reply is a row with `trace_id` `owner-instruction`, kind `reply`, `to` `owner-web`, body `v, kind, at, source, instruction: SEQ, text`; the command refuses a SEQ that is no instruction addressed to the caller. The service shows a reply only when its `posted_by` is the configured orchestrator, under the instruction `SEQ`. `GET state` gives the owner `speech` (true when `speech_url` is set) and `instructions: [{seq, text, at, delivered, taken, replies}]`; `App.tsx` passes the owner state to the header, which shows no microphone without `speech`.
6. The sidecar gets one exact location for `/next/api/transcribe` with the same five headers, a 10 MiB body and 90 seconds.

## Open points

- O1. Which interface has the speech service at home? Options: (a) OpenAI-compatible, `POST <speech_url>/v1/audio/transcriptions` with multipart `file` and `model`, bearer token from `speech_token_file`. (b) Another interface that the owner names; only the forwarding function changes. Default: (a).

## State and ownership

The owner service owns the rows and keeps no state. The speech service's address and token stand in `owner-web.toml` and its token file (mode 0600), never in the repository. Every computer running `plangraph owner` is updated before the first instruction is stored.

## Call paths

- E1. `POST /next/api/transcribe`.
- E2. `POST /next/api/instruction` and `GET state`.
- E3. `plangraph owner instructions|reply`, and the delivery thread.
- E4. The sheet on the page.

## Reuse

`store.rs` rows and `requests.rs` request ids, `deliver.rs` and the pass files, `ureq`. The multipart body is built in the service; no new dependency.

## Tests

- X1. E1, changed. cargo target plangraph-cli::owner_web::instructions::audio_is_forwarded_and_nothing_is_stored. Asserts B2's text reply, limits and unchanged rows against a stub speech service.
- X2. E2, changed. cargo target plangraph-cli::owner_web::instructions::a_sent_text_is_stored_once_with_login_and_time. Asserts B1's one row after a repeat, and the limits with umlauts, emoji, quotes and newlines.
- X3. E2, changed. cargo target plangraph-cli::owner_web::instructions::only_the_owner_writes_and_reads_instructions. Asserts B1's refusals and empty list for another login.
- X4. E3, changed. cargo target plangraph-cli::owner_web::instructions::the_orchestrator_reads_takes_and_replies. Asserts B3's command output, the delivery line appended after a service restart, and that a reply shows under its own instruction of two while another principal's does not.
- X5. E1, changed. cargo target plangraph-cli::owner_web::doors::the_audio_location_passes_only_what_the_service_checks. Asserts B2's sidecar location.

Page tests, failing today, at all three screen sizes: `ui/tests/dictation.spec.ts` "dictated text can be corrected and nothing is stored before Send" (stubbed recorder), "too long a text cannot be sent" and "without speech there is no microphone and the reply stands under its instruction".

## Non-goals

No speech service, no streaming, no kept audio, no chat with other agents, no command execution from the text, no second page.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E2 | A sent text is stored once as an owner instruction with login and time. | X2 X3 |
| B2 | E1 E4 | Speech becomes editable text and nothing unconfirmed is stored. | X1 X5<br>judged E4: the check format takes no TypeScript test / the named page tests pass / `npm --prefix ui run check` |
| B3 | E3 | The orchestrator reads it as new and its reply shows on the page. | X4 |

The card's `check_cmd` passes. Live: `evidence_after_deploy`.
