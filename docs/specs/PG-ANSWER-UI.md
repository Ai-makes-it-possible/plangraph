# PG-ANSWER-UI

- plan_source: keeper item `plangraph:PG-ANSWER-UI`, read 2026-12-22 12.47 UTC
- base commit: 89a16b692
- card SHA-256: cccaa5e2dc7d238286f35a93b8183ae67f3e2f8a50968a93ca8bca382390c2e7
- tree SHA-256: acaaf0988b912da640916567f86560df8553e7fed23523392568348f00982149
- evidence_after_deploy: one real answer of the owner with its keeper message number, its confirmed delivery to the receiving session, and the refusal of the same request without login.

## Objective

One Rust service lets the owner save answers and the project order from the web page. Every write is a durable keeper message under his login name. On the page another login can write nothing and reads nothing of the owner's: its state has `can_write: false`, empty `answers`, an empty `order` with `seq` 0 and `can_undo: false`.

## Decision sources

- D-7480 (owner, 2026-12-22): the page may save answers, project order and settings through his login; every write goes through the keeper with his name, never around it.
- D-7481: saving through his login, with name, time and undo, is the human approval of D-1126 (a). Agents only read the order.
- D-1013: the router mirrors stay. The decision row and the close of the item remain a step of the session that receives the answer.
- D-759 option A: the hop from the login proxy to this host is mutual TLS. The clear-text port of the static page is never a write path, because a host on the same network could forge the login header there.
- D-7207: new code is Rust; no Python line changes in this item.

## State and ownership

- The store is the keeper table `messages` (`src/plangraph/keeper/store_messages.py::MessagesMixin.post_message`): append-only and numbered. No new table and no new keeper verb.
- The service has its own keeper principal `owner-web`, role `worker`, no projects. An empty project list allows no claim and no item change (`src/plangraph/keeper/store.py::_require_project`).
- The keeper writes the name of the authenticated caller into `posted_by`. A row is of the owner's channel only when `posted_by` and `from` are both `owner-web`, a pair that no other sender can produce; every other row with the same `trace_id` is skipped. The field `from` alone is not enough: a router may name a registered host there. A row of the channel counts only when its body has exactly the fields of version 1. One that this program cannot read (a field it does not know, another version, a body of another form) is never skipped silently (E10).
- Chain rule: a row takes effect only when its `replaces` is the number of the row in effect before it for the same item, or for the order. A late or second write with an old number stays in the log and changes nothing. A row this program cannot read takes the place of the row in effect unless its `replaces` names another number. So a write that arrives after its time limit, a restart and two running services cannot damage the state, and no lock file is needed.
- The service keeps no state of its own. It reads the keeper on every request.

Message bodies, version 1. `trace_id` is `owner-answer`, `owner-order` or, later, `owner-setting`.

| Kind | `key` | `to` | Body |
| --- | --- | --- | --- |
| answer | canonical item key | receiver of the project | `v`, `kind`, `login`, `at`, `source` = `web`, `options`, `labels` (E5), `text`, `replaces`, `epoch` and `question_sha256` of the item as the service read it (the digest of its title, description and choices and of whether it allows several answers) |
| order | empty | `owner-log`, a name without a session | `v`, `kind`, `login`, `at`, `source` = `web`, `order`, `replaces`, `previous` (the order in force before), and `undo_of` for an undo |

`text` has at most 2000 characters. The keeper counts 4096 bytes after its own JSON writing, where every letter outside ASCII takes 6 bytes or more (`src/plangraph/fleet_bus/contract.py::BODY_MAX`). The service counts the same way and refuses a longer body with the number of characters that are too many; it never cuts.

`labels` is the one field of version 1 that may be missing: a row without chosen options has none, rows written before the field existed have none, and a row whose body would be longer than the keeper takes with them is stored without them, so that an answer that fits without its words is never refused. A service or a command built before the field does not count a row that has it and does not say so; every computer therefore gets the new program before the first answer is saved.

One reader function in `store.rs` serves the service and the two commands. It pages with `trace_id`, `key` and `since`, because the keeper returns the oldest 1000 rows first, and goes on through skipped rows until a page is not full.

## Call paths

Browser, login proxy (login and second factor), mutual TLS sidecar on this host, unix socket, `plangraph owner serve`, keeper HTTP API.

- E1 `plangraph owner serve` listens on one unix socket and on nothing else. After `accept` it reads the peer credentials. The user id must equal `proxy_uid` of the configuration, the user id of the sidecar's worker process; any other peer is closed before a byte is read. The binary refuses to start when `proxy_uid` is its own user id. The rule for peers is an argument of the library function `serve`, so tests pass their own; the binary has no switch for it.
- E2 checks for every request, in this order: header at most 8 KiB, body at most 8 KiB, 10 seconds to read a request, 15 seconds for the whole request with all keeper calls, each keeper call with the rest of that time as its limit; `Host` equals the host of `origin`; exactly one `Remote-User` that is not empty, else 401.
- E3 checks for every write: method POST; path is one of the POST paths of `owner_web/serve.rs::ROUTES`; `Remote-User` equals `owner_login`, else 403; exactly one `Origin`, equal to `origin`; `Sec-Fetch-Site`, when present, is `same-origin`; `Content-Type` is `application/json`. The order of the checks does not leak which one failed: the answer names only `not allowed`; the reason goes to the journal without header values.
- E4 paths:
  - `GET /next/api/state`: `{can_write, login, answers: {key: {options, labels, text, login, at, seq, to, delivery, item_changed}}, order: {order, login, at, seq}, can_undo}`. `answers` holds the answer in effect per item. `order` without a saved order has `seq` 0 and the start value. An item whose row in effect this service cannot read has no entry in `answers`; it is listed in `unreadable: [{key, seq}]`, a field that is there only then. An order it cannot read is `{order: <start value>, login: null, at: null, seq, unreadable: true}` with `can_undo: false`.
  - `POST /next/api/answer`: `{request_id, key, options, text, replaces, shown}`; `shown` names the question the page showed (E5) and is not stored.
  - `POST /next/api/order`: `{request_id, order, replaces}`.
  - `POST /next/api/undo`: `{request_id, replaces}`; writes `previous` of the order in effect as a new message. An undo of an undo brings the later order back. A changed start value in the configuration has no influence on it.
  - Any other path or method: 404 or 405, nothing written.
- E5 an answer: after the lookup of E7 the item is read with the keeper verb `show` in JSON form, which also resolves an old name; from then on only the canonical key is used. The item must be `open`, `claimed` or `in_review`, wait for the owner, and not be of kind `decision`. Option ids are distinct and all among the item's `choices`; more than one only when the item allows several answers: `choices.multiple` when that field exists, else one line `Several answers: yes` in the block `Decision parts:` of the description, which ends at the first blank line or the end of the text, one setting per line; a doubled or other value and a second heading count as missing. The id `done` is allowed for an `operator_task` that has no options. At least one option or a text that is not blank is needed. The page may show the question from a file that is minutes old, so `shown` is the lower-case hex SHA-256 of the UTF-8 text of these parts joined by U+001F: title, description, `choices.default`, then for each option in the item's order its id, label and consequence; raw values of the item, a missing one is the empty text, without choices the list ends after the default. A value that is not 64 hex digits is 400. When it differs from the item that this request read, the answer is 409 `{saved: false, changed: true, reason, question: {title, description, choices}}` with the raw values of that item, sent whole, and nothing is written. The order is: the lookup of E7, `replaces`, closed or not waiting or a decision record, `shown`, the options. Before any of these refusals, and every other 409 or 422 that lies in the item or the chain, the service looks once more for the row of the `msg_id` and answers from it when it has arrived. The keeper has no check that joins this read with the write. So the answer names the `epoch` and `question_sha256`, the digest of the whole question it was given for, so a title or description changed between the read and the write shows too; `item_changed` is true when the item's `epoch` or that digest is now another, or the item is not there, and the receiving session compares both before it acts. The answer also keeps the words of what was chosen: `labels` holds, in the order of `options`, the label of each chosen option as the item had it in the read that took the save, and `Done` for the id `done` of a task without options. The browser sends no words.
- E6 an order: 1 to 100 distinct project keys of the form `[a-z0-9][a-z0-9._-]*`.
- E7 the service takes one write at a time, so a repeat waits for the request it repeats, and there is one service per keeper. `request_id` is a UUID of the browser. The keeper's `msg_id` is the SHA-256 of the service's own key, the path and the `request_id`, so nobody else can occupy it. First the service looks for that `msg_id`, before it reads any item. A stored row with the same submitted content is answered as in E8 and nothing is written, whatever `shown` says, and also when the item was renamed since or cannot be read; only an old item name is resolved for this comparison, the name in the request and the key of the row from one read of the keeper's `aliases`. A stored row with other content is refused with 409 `request_id was used for something else`. Only then `replaces` is compared with the row in effect; a difference is 409 with the current value,.
- E8 after the write the service reads the row by `msg_id`, compares its `msg_id` and content with what was sent and applies the chain rule. `{saved: true, value, login, at, seq, to, delivery}` is sent only when the row is in effect. The `value` of an answer is `{options, labels, text}`, `labels` empty where the row has none. A 409 for another answer in effect has the same `value` and says `item_changed` for it. The 409 is known before that question is asked: asking takes at most 1 second and never more than what is left of the time for the work less 1 second for the last look-up and the reply; when too little is left it is not asked. The field is left out when the keeper has not said. When the row in effect cannot be read, the 409 has `value: null`, its `seq` and `unreadable: true`; a write whose `replaces` names that `seq` replaces it. When the keeper refused, the answer is 502 `{saved: false, reason}`, or the 409 of E7 when a second request with this `request_id` and other content wrote first. When the outcome is not known (time limit, lost answer, or a worker still busy at the limit for the work, which is shorter than the limit of the connection), it is 504 `{saved: false, unknown: true}`; the browser repeats the same request, and E7 finds the row or writes it.
- E9 `plangraph owner answers [--since SEQ] [--key KEY] [--json]` and `plangraph owner order [--json]` read with the caller's own keeper profile. Both forms of `answers` give the labels with the option ids, so the receiver reads what was chosen. `plangraph owner answers --take SEQ` prints the answer and then acknowledges it (`ack_message`); the keeper accepts that only from the addressee. `delivery` is the keeper's `confirmed` or `unconfirmed` and means exactly this take. A wake-up of a session does not count as delivery. `--take` of a number that another replaced is refused and shows the row in force; of one taken already it says so, shows it and acknowledges nothing. The receivers in the configuration are therefore names of keeper principals.
- E10 a row of the channel that cannot be read: the commands name it on stderr, `#<seq> <key>: written by a newer program, update this one` (`order` for an order), `--json` lists it as `"unreadable": [{seq, key}]`, and the exit code is not 0. The older answer or order that such a row may replace is not given as the one in effect. `--take` of such a row, or of an answer that such a row replaced, is refused, names that row as unreadable and acknowledges nothing. The service names it in its journal and tells the page as in E4. Rows of other senders stay without a word.

Configuration: a file `owner-web.toml` in the configuration folder of plangraph, with the login of the owner, `origin`, `socket`, `proxy_uid`, the keeper address, the file that identifies the principal, `start_order`, `receivers` and `default_receiver`. It is a file of its own because the site file refuses unknown sections, and an older binary must keep reading that. The repository holds only an example with invented names.

Proxy files, changed in the repository, installed as separate live steps:

- `deploy/keeper-proxy/nginx.conf`: one location `^~ /next/api/` in the mutual TLS server. It answers 404 unless the host header is the page's host, because the keeper's own address enters by the same sidecar without a login check. Methods GET and POST, body 8 KiB, upstream the unix socket; it passes `Host`, `Origin`, `Sec-Fetch-Site`, `Content-Type` and `Remote-User` and drops all other request headers.
- `deploy/keeper-proxy/docker-compose.yml`: the folder of the socket is mounted read-only at `/run/owner-web`.
- `deploy/keeper-proxy/README.md`: the exact request to the owner of the login proxy: every path of `owner_web/serve.rs::ROUTES`, each with its method, goes to the sidecar after the login check; a `Remote-User` sent by the browser is removed first and set only from the login check; every other path below `/next/api/` answers 404; the address of the keeper refuses every path below `/next/api/` at the proxy itself. The file also lists the live checks after the step: a write without login, with another login, with a header `Remote-User` from the browser, by the keeper's address, by the clear-text port of the static page and from a foreign origin. Each must be refused.

## Reuse

`rust/plangraph-cli/src/fleet_msg/endpoint.rs::Keeper` is the message client that exists; it gets a post request and a time limit per call, and is opened to the module `owner_web`. No second client. `hyper`, `hyper-util` and `http-body-util` are already in `rust/Cargo.lock`; `tokio::net::UnixStream::peer_cred` gives the user id. Commit 4f0791bd2 and ec3a1f45d (older Python attempt, never merged) are a source for refusal cases, not for code.

## Tests

Every test file has at most 400 lines. `tests/owner_web/` holds the parts of one test program; it calls `serve` with a socket in a temporary folder and a stub keeper on the loopback address.

- T1 `writes_need_the_owner_through_the_proxy`: no login, another login, two login headers, wrong peer user id, foreign origin, missing origin, `Sec-Fetch-Site: cross-site`, form content type, GET on a write path, unknown path, wrong host. Each is refused and the stub keeper saw no POST.
- T2 `answer_is_saved_only_after_read_back`: stored with name, time and source; a stub that refuses, loses the write, or returns another body never leads to `saved: true`.
- T3 `answer_checks_the_item`: unknown, double and several options, `done` beside options, closed item, item that does not wait, kind `decision`, blank answer, text too long in ASCII and in letters outside ASCII, old name of a renamed item, choices that changed later.
- T4 `order_and_undo`: save, undo, undo again, undo after the start value of the configuration changed.
- T5 `unknown_outcome_is_resolved`: the stub stores the row and drops the answer; the repeat finds it. A repeat with other content is refused. A late write with an old `replaces` has no effect, also after a restart.
- T6 `foreign_rows_do_not_count`: rows of a router, a host and a signed sender with the same `trace_id` change neither the service nor the commands; the row in effect stands behind more than 1000 such rows.
- T7 `real_keeper_round_trip`: the keeper of this checkout with the principals `owner-web`, a router and a receiver. Save, read back, take by the receiver, refusal of the take by another principal, `owner-web` cannot claim or edit an item, a text at the byte limit is stored and one above is refused by the service.
- T8 `starts_only_with_a_foreign_proxy_uid`: the built binary with its own user id in `proxy_uid` ends with an error.
- T9 the location in `nginx.conf`: host check, methods, only the five headers.
- T10 the words of a choice: stored from the service's read of the item, returned by the state, the reply to a save, the 409 and the commands after the item changed and changed back; a row without them still counts. The cases of `item_changed` stand in `tests/owner_web/replies.json`, which the page's stub follows.
- T11 a row no program knows (an additional field, another version, a body that is no object) is named by the commands with exit code not 0, is not acknowledged, hides the older answer or order from the commands and the state, and a write that names its number replaces it; a row that replaced nothing is named and changes nothing.
- T12 a keeper that is slow to give the items does not delay the 409; six long labels that do not fit are stored without labels.

## Non-goals

- Settings (`WEB-NEXT-SETTINGS-EDIT` adds one path on the same checks), the page (`WEB-NEXT-QUESTIONS`, `PG-PROJECT-PRIORITY`), the close of an item by the service itself.
- Card questions of running workers (table `questions`): their answer verb needs the router role, which this service must not hold. `QUESTION-ONE-CONTRACT` joins both kinds.
- Installing the service, the token, the sidecar and the login proxy step: live steps after the merge, `PG-ANSWER-EDGE-LIVE`.

## Acceptance

T1 to T9 pass; `plangraph owner --help` lists the three commands; the unit file and the example configuration are rows of `deploy/manifest.toml`.

Known limit, stated in `docs/owner-web.md`: a process with root or container rights on this host, or a process of the account that runs the service, can still write in its name. That account already runs the keeper and holds the keys of all its principals, so a separate account for this service alone would not change it; moving the keeper to an account of its own is a separate step. The checks keep out other hosts, other logins, foreign pages and every keeper principal but `owner-web`.

## Review r1

GPT 6.2 high, 2026-12-22, 16 points. Taken in: 1 to 6, 8 to 15. Point 7 (own service account): rejected, see the known limit. Point 14: the switch is gone; the way through the real proxy is checked live, because no test host has it. Point 16: files are at most 400 lines and the commits follow the order contract, service, proxy files; it stays one item because each part alone gives the owner nothing.
