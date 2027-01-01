# The owner's write path of the web page

`plangraph owner serve` lets the owner save answers and the project order from the page (D-7480, D-7481).
Every successful write is a durable keeper message of the principal `owner-web` under the authenticated
login. Readers and other logins get `can_write: false` and no data saved by the owner. Specs: `docs/specs/PG-ANSWER-UI.md`,
`docs/specs/WEB-QUESTIONS-MORE-OPTIONS.md`
and `docs/specs/WEB-QUESTIONS-HISTORY.md`. Code: `rust/plangraph-cli/src/owner_web/`.

Way of a request: browser, login proxy (login and second factor), mutual TLS sidecar
(`deploy/keeper-proxy/`), unix socket, `plangraph owner serve`, keeper HTTP API.

## Who may write

- The socket admits one peer user id, `proxy_uid`; any other process is closed before a byte is read.
- Every request names the page's `Host` and one `Remote-User`. Header and body are at most 8 KiB each; a
  request is read in 10 seconds and answered in 15.
- A write is a `POST` of JSON by a login allowed to use the route, with the page's `Origin` and, when sent,
  `Sec-Fetch-Site: same-origin`. The journal names the failed check when admission is refused.
- `Remote-User` identifies the caller. On writes, a present `Plangraph-Login` must occur once and
  contain exactly that login. An empty, repeated, unreadable or different value gets 403 with
  `not allowed`.
- Before the owner enables forwarding in the running sidecar, a missing header still allows the
  owner’s answer, order, undo, reminder and information request writes under the existing checks.
  Owner and reader profile writes get 403 with `profile not set up yet`.
- The page sends the header on each state read, starting before it knows the login. The boolean
  `login_header` reports whether it reached the service, regardless of its value. When it is false,
  the owner and reader menus show “Profile not set up yet” in place of the form, and the reader sees
  “Saving is not set up yet” with no save buttons. The next state read picks up a forwarding change
  in the open page.

## The proof that a save is kept

`rust/plangraph-cli/tests/owner_web/kept.rs` puts the real parts together: the built page in a real
browser, a test proxy that does what the login proxy and `deploy/keeper-proxy/nginx.conf` do, the service
behind its unix socket, and the keeper daemon on a scratch PostgreSQL. It answers, reloads, restarts
service and keeper, changes the answer, saves while the keeper is down and after a lost reply.
The first CI UI shard runs it with the checked build, Chromium and a disposable PostgreSQL
inside the loopback-only build jail. The proof needs PostgreSQL server tools (`PG_BIN`)
and psycopg (`PLANGRAPH_TEST_PG_PYTHONPATH`) for a local run.

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --features web-save-proof --test owner_web -- --exact kept::a_save_is_kept --nocapture
```

The installed `plangraph owner serve` admits only a peer of another user id, which needs root to make. The
test therefore serves with the same code and admits its own user, and shows beside it that the installed
command starts on the same settings and closes a peer that is not the proxy.

## Who is signed in, and the profile

The page shows the signed-in login. With `sign_out_url` set, "Change user" leads to the login proxy's
sign-out address with the page as `rd`, so that the next login comes back to it. The service keeps no password.

A profile per login holds a shown name (at most 64 characters, empty for the login), the colours
(`system`, `light`, `dark`), a language for dates and numbers and, for a reader, the order of their projects. The owner's order stays the saved
order. It is a chain of rows of trace `owner-profile` under the login, to `owner-log`, which no receiver reads.
Whoever reads the keeper can read it: the owner and the owner's agents. No web login reads another's, and a
profile takes no other field.

`[readers]` names logins that read, each with its projects: `guest = ["demo"]`. A reader's login has only
letters, digits and `._@-`, at most 64, does not start with a dot and is not the owner's name
in any case of letters, or the service does not start. A reader may `GET state`, which holds their
projects and their profile and nothing the owner saved, and may `POST profile`. Every other login reads nothing
and writes nothing. The service gives a reader no content of an item; that comes from the published data.

The published files are served outside the service. The publisher writes files of each reader
(`deploy/README.md`), but a web server must choose them by the signed-in name and refuse everything else
(`docs/specs/WEB-LOGIN-AND-USER-PROFILES.md`, "Hand-over"). Until it does, let no reader through to the page.

## Settings requests

The owner sends settings requests to `POST /next/api/setting`.
The request body takes `{request_id, key, value, before, replaces}`, where the key is the
setting ID in `settings.json`. An integer requests an edit of the shown source value `before`, and a null
value takes back the request named by `replaces`. The route requires `Plangraph-Login` to match the owner.
The owner's state includes `editable_settings` with per-key bounds and `settings` with current wish revisions.
When the wish chain cannot be read, the state has `settings_unreadable` and still includes the bounds.
An unreadable wish in an otherwise readable chain gives its `seq` and `unreadable: true`.
An `owner-setting` message to `owner-log` has the setting ID as its key and records the login, time,
proposed value and previous source value. The publisher opens the repository proposal using that event
number. [Settings editor](settings-page.md#edit-a-setting)

## Paths

| Request below `/next/api/` | Body | Success |
| --- | --- | --- |
| `GET state` | | `{can_write, login, login_header, answers: {key: {options, labels, text, login, at, seq, to, delivery, item_changed, taken_known, taken_at}}, order: {order, login, at, seq}, can_undo}`, and `unreadable: [{key, seq}]` when there is such an item; `later: {key: {day, at, seq}}` and `asked: {key: {text, login, at, seq, to, delivery, item_changed, taken_known, taken_at}}` when there are any; a request taken back is `{seq, withdrawn: true}` there; `taken_known: false` when the time it was taken could not be asked in time, and `lists: {key: {option, sha256, items: [{key, title}]}}` when a question has a lift list |
| `POST answer` | `{request_id, key, options, text, replaces, shown}`, and `lift_shown` when the page showed a list | `{saved: true, value: {options, labels, text}, login, at, seq, to, delivery}` |
| `POST later` | `{request_id, key, day, replaces}`; an empty `day` takes the reminder back | `{saved: true, value: {day}, …}` |
| `POST more` | `{request_id, key, text, replaces, shown}` | `{saved: true, value: {text}, …}` |
| `GET history` | | `{items: {key: {answered: {at, by}, cancelled: {at, by}}}}` from the keeper's change log, read at most once in 30 seconds, an answer of the keeper entry by entry up to 64 MiB and then on after the last whole entry, with `read_at`, the time of that reading, `loading: true` until the log was once read to its end and `failed: true` when the last one did not succeed and what it gives is from before; the owner's login only |
| `POST order` | `{request_id, order, replaces}` | `{saved: true, value: [project], …}` |
| `POST undo` | `{request_id, replaces}` | as for the order |
| `POST profile` | `{request_id, name, colours, order, replaces}` and optional `language`; `order` is empty for the owner | `{saved: true, value: {name, colours, order}, …}` with `language` when stored |
| `POST setting` | `{request_id, key, value, before, replaces}`; a null `value` takes back the wish | `{saved: true, value, login, at, seq, to, delivery}` |

The service takes one write at a time, so a repeat waits for the request it repeats; run one service per keeper.

`request_id` is a UUID of the browser. `replaces` is the `seq` of the value the page shows, 0 for none.
`shown` names the question the page shows, which may come from a file that is minutes old: the lower-case hex
SHA-256 of the UTF-8 text of these parts joined by U+001F: title, description, `choices.default`, then for each
option in the item's order its id, label and consequence. A missing value is the empty text; without choices the
list ends after the default. It is compared after the lookup of `request_id`, `replaces` and the state of the
item, and before the options; it is not stored.
A question may have a lift list: the items that one of its options frees from the owner's mark
([lift by the owner's answer](keeper/lift.md)). Only the owner receives lift lists.
The owner's page shows exactly the keys and titles of `lists` and keeps no list of its own; a chosen
lifting option is dropped when the list changes. A save is stored only when `lift_shown` is the `sha256` of the list in effect, or both are
absent; otherwise it is answered like a changed question, also when the keeper does not know the verb.
A save with a hash is written by the keeper verb `lift-answer`, which checks the list and appends in one
step; a keeper that lacks it stores nothing and the save is answered the same way.
An order without a saved one has `seq` 0, `login` and `at` null and the configured `start_order`.

Where the service delivers to sessions ([below](#how-a-session-learns-of-a-row)), the owner's `GET state` also
holds `sent: {key: {seq, state, to, at}}` for the answer `seq` of a key: `saved` (not yet sent), `delivered` to
the role `to` at `at`, `taken` at `at`, or `overseer` (nobody has taken it and the overseer was told). A saved
`POST answer` says `sent: {seq, state: "saved"}`. A reader is told nothing of it.

`GET state` also names, each only where there is one: `sign_out`, `profile: {name, colours, order, seq}` of the
login, and `reader: {projects}`. A reader's `order` holds their projects, those of the profile's
order first, with the profile's `seq` where it orders any.

| Status | Body | Meaning |
| --- | --- | --- |
| 400, 408, 413, 422 | `{saved: false, reason}` | The request or the item does not take this write. |
| 401, 403, 404, 405 | `{saved: false, reason}` | Not allowed. |
| 409 | `{saved: false, reason, value, login, at, seq, to, delivery}` | Another value is in effect; the fields show it. With none in effect `value` is null and `seq` 0. For an answer it also says `item_changed`, unless the keeper cannot say in time (at most 1 second). A row the service cannot read gives `value: null`, its `seq` and `unreadable: true`. |
| 409 | `{saved: false, reason: "request_id was used for something else"}` | |
| 409 | `{saved: false, changed: true, reason, question: {title, description, choices}}` | The question differs from `shown`; show this one and ask again. Nothing was written. |
| 502 | `{saved: false, reason}` | The keeper refused. |
| 504 | `{saved: false, unknown: true}` | The outcome is not known. Repeat the identical request: it finds the row or writes it. |

## What is stored

Rows of the keeper table `messages`, bodies of version 1.

| Kind | `trace_id` | `key` | `to` | Body |
| --- | --- | --- | --- | --- |
| answer | `owner-answer` | item key | the receiver of the project | `v, kind, login, at, source, options, labels, text, replaces, epoch, question_sha256`, and `lift_sha256` when a list was shown |
| reminder | `owner-later` | item key | `owner-log` | `v, kind, login, at, source, day, replaces` |
| request for information | `owner-more` | item key | as for an answer | `v, kind, login, at, source, words, replaces, epoch, question_sha256` |
| order | `owner-order` | empty | `owner-log` | `v, kind, login, at, source, order, replaces, previous`, and `undo_of` for an undo |
| profile | `owner-profile` | the login | `owner-log` | `v, kind, login, at, source, name, colours, order, replaces`, with optional `language` and a `language_chosen` marker when the request supplies it |
| setting | `owner-setting` | the setting ID | `owner-log` | `v, kind, login, at, source, value, before, replaces` |

A row is the owner's only when `posted_by` and `from` are both `owner-web`, and it counts only when the body
has exactly these fields. It takes effect only when `replaces` is the number of the row in effect before it,
so a late or second write changes nothing. The service keeps no saved value of its own; of what it sent to
sessions it keeps a record beside the pass files ([below](#how-a-session-learns-of-a-row)).
`labels`, the words of the chosen options as the item had them when the answer was saved, is left out when
nothing is chosen, and when the body would be longer than the keeper takes with them.

A reminder and a request for information are not answers: the item stays open and nothing counts as answered.
Their `trace_id`s are their own, so a program that does not know them does not read them. A request holds its
words in `words`, not `text`, and empty `words` take it back. An answer saved after a reminder ends it: the page
no longer counts that reminder, and nothing more is written.

A text holds at most 2000 characters and the whole body at most 4096 bytes as the keeper counts them (a
letter outside ASCII takes 6 or 12). A longer text is refused with the number of characters too many.

`item_changed` is true when the item's `epoch`, title, description, choices or whether it allows several
answers differ from what the answer was given for, and when the item is not there.

## Read commands

They use the caller's own keeper profile, `PG_URL` and `PG_TOKEN_FILE`.

```
plangraph owner answers [--since SEQ] [--key KEY] [--json]
plangraph owner answers --take SEQ [--json]
plangraph owner order [--json]
```

Each chosen option is printed with its stored words (`chosen <id>: <label>`, in JSON `labels`).
`--take` prints the answer with `item_changed` and then acknowledges it; the keeper accepts that only from
the addressee. `delivery` is `confirmed` once the addressee has acknowledged the message, by `owner answers --take` or by
`fleet-msg ack`; it means nothing else. When `item_changed` is true,
read the item again before acting. `--take` reads the channel once and takes the answer, the rows it cannot
read and the number of a newer answer from that one reading. `--take` of an answer that a newer one replaced is
refused, names the answer to take and shows the row in force, or names the newer row as one that cannot be read;
of a row taken already it says so, shows it and acknowledges nothing. A SEQ whose own row cannot be read is
refused with that row's `written by a newer program` line, and any other SEQ that is not in effect with
`message SEQ is not an answer in effect`. The decision row and the close of the item stay a step of the receiver
(D-1013). `--take` of a request for information prints its text, says that the owner asks for more information
and acknowledges it (JSON: under `requests`). `owner answers` lists the open ones, those neither taken nor taken
back, after the answers, and in JSON in that list of their own, never among `answers`; `--since` and `--key`
narrow them as they narrow answers.

## How a session learns of a row

The service sends pass notices only for answers and finished tasks. Five minutes after a save, it adds
one line to the asking session’s [pass folder](pass-command.md). The owner can change the save during
that window, and the service sends the last saved state.
Nothing types into a session, and no words of the answer or of the owner leave the keeper:

```
14:05 owner answer demo:ASK #812: read it with: plangraph owner answers --key demo:ASK
```

It looks every 30 seconds.

- **Who is told.** The item's `owner`, the session that asked, without its counter (`writer-3` is `writer`),
  so a successor gets the line. A regular `ROLE.events` file can queue the notice before the first wait.
  A nonnegative count in `ROLE.seen` records a completed wait. On Linux, a currently held exclusive
  `ROLE.lock` also registers a listener. The service observes that lock without acquiring it.
- **Urgent.** `ROLE.urgent` gets the line too when the asker is blocked: the item's `choices.blocks` is there
  and does not begin with `nothing`, or, without that field, its `unblocks` names an item. It gets no second
  one for a line that the role has taken or has read.
- **Taken.** Once the role's seen mark has passed the line. A line not taken 35 minutes after it was sent goes
  to the overseer's role too, once.
- **Fallback.** When the asker has neither a queue nor a registered wait, or the item names no
  asking session, the registered overseer gets the line with the reason. Delivery stays pending
  while the overseer lacks a registered wait or a selected destination has a write failure.
  On Linux, readiness and fallback delivery require the overseer to hold its wait lock.
  On other Unix systems a completed wait counts as registration. For a direct fallback the
  page shows `Saved` until a fresh seen mark covers that exact event line.
- **Settings.** Set `pass_dir` to the folder on which this computer’s sessions wait. Set
  `overseer_role` to the overseeing session’s role in that folder. Defaults are `pass` below
  the plangraph state folder and the role `overseer`. The service checks at startup and on
  each delivery round and logs changes in listener and overseer readiness.
  `plangraph setup check --component pg-owner-web` checks the same listener, destination, lock and
  delivery state requirements without opening the token. The default settings come from the service’s
  merged command environment. To check the file passed to
  `owner serve --config FILE`, run `PLANGRAPH_OWNER_WEB_CONFIG=FILE plangraph setup check --component pg-owner-web`.
  The check returns 1 for missing settings or unusable notice requirements and 2 if configured
  settings fail to read or validate.

Repeating an identical answer with the same request ID returns the saved sequence, even when the notice folder has no listener.

### Moving the notice folder

Keep the same settings file when changing `pass_dir`. Leave the old folder readable so the service
can recover pending notices and check acknowledgments against the original event lines.

If you change folders before the first start after an upgrade, the service looks for the old
delivery record in the default pass folder. If the old folder was custom, set `previous_pass_dir`
to its absolute path in `owner-web.toml` before starting the upgraded service. Use the directory
that contains `owner-web.sent.json`. A missing record at an explicitly supplied location prevents
delivery. Run `plangraph setup check --component pg-owner-web` with the overseer waiting.

The service merges the old and new records before saving the new folder location in the
Plangraph state directory. It keeps the earlier delivery cutoff. Answers whose five-minute
grace period expired at or before that cutoff stay out of delivery. If the state directory
is unavailable, delivery can continue with an existing writable record. Keep the previous
folder setting available for a later move if the service could not save the location.

`owner-web.sent.json` tracks progress in each pass folder. A retry to the same destination reuses
the existing event line. A delivery failure leaves the answer saved in the Keeper and pending for a
later round. The journal reports the failure once until delivery succeeds. Use `plangraph owner answers`
to list open requests and `--take <seq>` to take an answer or request.

The page says at an answer `Saved`, `Delivered to <role> at <time>`, `Taken at <time>` or `Nobody has taken it
yet, the overseer was told`. A take that the named session has recorded (`--take`) is said instead, until
the asker has taken the line. For an answer of which the service says nothing, the page says whether the
receiving principal has acknowledged the message (`Not read by <name> yet`, `Taken by <name>`); of a request it
says that it waits until a session of the project reads it and that nobody is told by itself.

## A row that cannot be read

A row of `owner-web` with a field this program does not know, of another version or of another form is never
skipped silently. Both read commands name it on stderr, `#123 KEY: written by a newer program, update this one`,
list it in `--json` as `"unreadable"` (there a request for more information also carries `"request": true`) and
end with an exit code that is not 0. The older answer or order it may
replace is not shown as the one in effect. The page says "Your answer to this is saved, but this page cannot
read it yet."

## Updating and going back

Update every computer that runs `plangraph owner` first, then the service, then the page. A program older than
this rule skips an answer with `labels` without a word, so every computer has the new one before the first
answer is saved.

After a way back to an older program, answers with `labels` are not read by it: its service shows such an item
as not answered, or with an older answer, and its commands leave them out. The rows stay in the keeper and are
read again after the next update.

An answer with `lift_sha256` is not read by a program that does not know the field, so the same
order applies, and the Keeper gets the lift verbs last.

## Configuration

`~/.config/plangraph/owner-web.toml`, example: `deploy/systemd/owner-web.toml.example`. The principal is
`owner-web` with role `worker` and no projects, which allows no claim and no item change. `receivers` and
`default_receiver` are names of keeper principals. The token file belongs to the user of the service and has
mode 0600; with another owner or mode the service does not start. Unit: `deploy/systemd/pg-owner-web.service`. The proxy
steps and live checks are in `deploy/keeper-proxy/README.md`.

Optional: `sign_out_url` and `[readers]` (above), and `pass_dir`, `previous_pass_dir` and `overseer_role`
([delivery](#how-a-session-learns-of-a-row)).

## Known limits

- A process with root or container rights on this host, or a process of the account that runs the service,
  can still write in its name. That account already runs the keeper and holds the keys of all its principals.
- The peer check compares a number. A host account with the user id `proxy_uid` passes it when it can reach
  the socket, so the home folder of the service's account stays closed to other accounts.
- An answer stays under the key it was given for; after a rename of the item the page shows the question as
  unanswered.
- The keeper stores no `choices.multiple`. A question takes several options when its description has the line
  `Decision parts:` and below it, on a line of its own and before the first blank line,
  `Several answers: yes`. With a second `Decision parts:` line the setting counts as missing. The Keeper [question rule](keeper/question-parts.md) reads the same block.

## Page titles and project paths

Questions history and decision details use the same page title as their lists. The Questions tabs and the All decisions link provide the way back.

Projects, Questions, Decisions, Now, Pull requests, Telemetry and Settings start with one visible title. Page controls share the title row and can wrap below it on a phone. Project and plan item addresses place the title at the end of the breadcrumb. Escape dismisses an open full breadcrumb title before closing wishes, an item or a phase. Project wishes load on opening. The project graph keeps its frame under the desktop panel. On a phone the wishes view replaces the graph controls and includes a way back.

On Now, the time next to the title shows how old the latest reading is. Run ages include time spent waiting and reflect that reading. A confirmed wait for a free place remains visible even when the host cannot verify the process.

## Project standstills on Now

Now shows one no-progress finding per project after 60 minutes with ready
work and no writer session, commit or closed item. Further observations update
the same finding. A commit, a writer or a closed item ends it. A project
paused in `groups.json`, hidden, or removed from the plan starts a new idle
period when it returns with ready work.

The Rust publisher checks Keeper ready items and closure times against
`plan.json`, the projected writer flag in `agents.json`, and the local Git
refs of the project's checkout in the host registry. It uses the
existing `PG_TOKEN_FILE` read login and `PLANGRAPH_WEB_GROUPS` setting.
The Git read does not fetch. Projects whose checkout is unavailable are marked
unread. Now puts each idle project in a chip with its name and elapsed time. Open the chip for the cause and start time. The unread-source count opens the list of failed reads. The age of the agent data is beside the Now title.

A finding can name exhausted writer model budgets, no writer session,
no free computer, or that all ready items wait for the owner. The publisher
reads the feeder's newest shadow decision from its local state by default.
Set `PLANGRAPH_FEEDER_SHADOW` to a fresh copy from the feeder host when the
publisher runs elsewhere. A missing or stale shadow decision is shown as
unread. The publisher keeps its project history in `project-no-progress.json`
beside `PLANGRAPH_STATE` and publishes the findings in `project-progress.json`.
The shared interface shell holds no finding. Each reader's copy contains only findings and
project-scoped source failures within that login's grant. The owner sees full source diagnostics.

An owner answer whose notice was never acknowledged is retried until a receipt exists, and the check opens the notice queue before it appends.
