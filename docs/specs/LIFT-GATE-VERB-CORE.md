# LIFT-GATE-VERB-CORE

- plan_source. keeper item plangraph:LIFT-GATE-VERB-CORE. Source digest SHA-256 51d9000115f1f3258f8e6cdb8b364dd98329b82a628912e6d9f40b88173f88e6 (of the item's block in the writer brief).
- base commit. 91f6ece84f1b16457aff367514f3404ef5641f70
- card SHA-256. 49cebaef94abc4aa77a5c91a8c3763e083639ad57ac6ae874821bad80adb58b5
- tree SHA-256. 1cd991ff0e7bd0876d5718d26feadfa28865ae2d3ef1f6980c8d26e1545491dd
- evidence_after_deploy. After the owner's yes on the page, `plangraph keeper --as router lift --answer SEQ` prints every key of the list of Q-MARKS-OFF-27-TASKS, and those items read `operator=false`.

## Dispatch prerequisites

- Item plangraph:PG-ANSWER-EDGE-LIVE
- Held at dispatch false

## Objective

A router command takes the owner's mark off exactly the items the owner freed by an answer on the page.

## Decision sources

D-7571 and D-7578: the lift rests on the owner's own answer, never on a decision row. At the base: answers are keeper messages of `owner-web` (`owner_web/store.rs`, `AnswerBody`); `operator` is an item column that the Python fold takes from `kind_set` events (`events.py`); Rust adds Keeper verbs and Store transactions as `python/review_return.rs` does.

Decided:

1. **The list field** is the newest row of the question in the Keeper table `messages` with trace `lift-list` to the recipient `bus-ack`, which `post_message` refuses to everybody, so only `lift-list` writes one; the Keeper connection refuses DDL, so there is no table of its own. The row holds `option` (the option that lifts, one of the item's choices), `keys` (ordered, 1 to 200, distinct, existing items) and the digest of the question as it was; its number is the revision (grows with every write, never reused). The router writes it with `lift-list QUESTION --option ID KEY...`; writing again replaces it; `lift-list QUESTION` alone writes a row with no keys, which removes the list. `lift_list` reads it, so the owner service needs no router right. **Access:** the question key and every target key are first resolved (aliases, items that moved to another project), and only then is the caller's read access to each live key checked with `worker_policy.check_project`, the limit `show` puts on a scoped worker; one key the caller may not read refuses the whole read with `key_not_readable`, which names no key and no project. `install` adds the verb to the phase worker's `VERBS` and `ACTIONS`.
2. **Its hash** is SHA-256 of the revision, the option id and the keys joined by U+001F, so a removed and re-created list has a new hash. The owner service sends with the state, per question with a list, `{option, sha256, items: [{key, title}]}`; the page shows exactly these and returns `lift_shown` with the answer. Another hash than the current one is answered 409 like a changed question. The stored answer carries `lift_sha256`, and is written by the Keeper verb `lift-answer`, which checks that the list with that hash is in effect and posts the message in one transaction, under the rules of `post_message` (`list_changed` otherwise); a Keeper without the verb refuses, and the page is answered 409. The page never marks a saved choice of the lifting option again: the owner selects it over the list on the page.
3. **The command** `lift --answer SEQ [KEY...]` is router only. In one Store transaction it checks, in this order, and refuses with the named cause: `not_owner` (row not posted by `owner-web` or login not the Keeper's `lift.owner_login` (the configuration is JSON)), `replaced` (`answer_head` of the key's message rows, read in this transaction in the shape `GET messages` returns them, is not SEQ; the new `store.rs::answer_head(rows) -> Option<i64>` is the whole fold of `follow`, one step shared with it: `take` for a readable row, `cannot_read` for an unreadable row of the service, and no number when the row in effect cannot be read), `withdrawn` (question cancelled or list removed), `no_list` (no row was ever written), `question_changed` (the answer's `epoch` or `question_sha256` is not that of the question now, by `store.rs::stored_digest`, as `requests.rs::answer` pins them, or the list was written for the question as it was before an edit; `owner_web/mod.rs` re-exports `answer_head` and `stored_digest` to the crate, and no type of the store leaves `owner_web`), `list_changed` (stored hash differs), `other_option` (chosen options are not exactly the lifting option), `has_text` (the answer holds free text), `not_in_list` (a named KEY), `unknown_key`. The question and the list are read again inside that transaction. Any refusal changes nothing. Without keys the whole list is taken.
4. **The effect** per open item with `operator=true`: `operator=false` and one `kind_set` event `{kind, was, wait, operator: false, answer_seq}` with the current kind and wait. The existing fold and integrity check read it, so neither changes. An item already unmarked gets no event; a done or cancelled item is skipped and printed. The first successful lift of an answer records the listed items that were open and marked, in a `messages` row with trace `lift-done`; the answer never takes another mark, so a replay leaves a mark that was set later, also on an item that had none on the first run.
5. **"Some"** is a different option and lifts nothing: a session writes the remaining list as a new question, and the owner confirms it with one click.
6. Without `lift.owner_login` in the Keeper configuration the verbs are not registered.
7. **Release order**: every computer running `plangraph owner` first, then the service, then the page, then the Keeper with the verbs, because an older program cannot read an answer with `lift_sha256`. While the Keeper answers `lift_list` with its no-route 404 (an older Keeper), the service sends no list, and saves an answer that carries no `lift_shown` as before, without `lift_sha256`; `lift` refuses such an answer. **A save that carries `lift_shown` while the Keeper does not know the verb (old release, rollback) is answered 409 and stores nothing.** A save without `lift_shown` while a list exists is answered 409 too. Merge only with the GO of the overseer.

## State and ownership

The Keeper owns the list and the effect. The owner service only shows the list and stores the hash. No second copy of the list exists.

## Call paths

- E1. `lift-list` and `lift_list`.
- E2. `GET state` and `POST answer` of the owner service, and `lift-answer`.
- E3. `lift --answer SEQ`.
- E4. The question page.

## Reuse

The verb registration and transaction of `review_return.rs`, the fold of `store.rs::follow` (`take` and `cannot_read`), the router write path `site/keeper_as/router_write.rs`, the `shown` check of `requests.rs::answer`.

## Tests

The Keeper tests start a test Keeper with the hooks. Without PostgreSQL they print the skip line and run on SQLite with the tables of the Keeper's migrations; the card's `check_cmd` fails on the skip line: acceptance needs a database.

- X1. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::lift::tests::only_the_router_writes_a_list_of_existing_items. Asserts B1's refusals and replacement.
- X2. E3, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::lift::tests::a_list_edited_after_the_answer_lifts_nothing. Asserts B2's `list_changed`, also for a removed and identically re-created list, and `question_changed` after an edit of the question or of an option reusing its id.
- X3. E3, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::lift::tests::some_and_free_text_lift_nothing. Asserts B3's `other_option` and `has_text`.
- X4. E3, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::lift::tests::each_wrong_answer_is_refused_with_its_cause. Asserts B4's other causes and unchanged items.
- X5. E3, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::lift::tests::one_event_per_item_and_integrity_holds. Asserts B5's events, second run and `verify_integrity`.
- X6. E2, changed. cargo target plangraph-cli::owner_web::lists::the_state_shows_the_list_and_the_answer_stores_its_hash. Asserts B6's items, 409 and `lift_sha256`, and against a Keeper without the verb a state without lists and an answer saved without the hash. cargo target plangraph-cli::owner_web::lists::a_keeper_without_the_verb_shows_no_list_and_takes_no_shown_list asserts the 409 of a save with a shown hash against such a Keeper, with nothing stored.
- X7. E3, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::lift::tests::a_hidden_answer_lifts_nothing. Asserts B4's `replaced` for the old and the new number after the unreadable replacement of `unreadable.rs::a_row_no_program_knows_is_named_and_hides_the_older_answer`, and a lift past a row that replaced nothing.
- X8. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::lift::tests::a_list_over_two_projects_is_read_only_with_access_to_every_key. Asserts B1's whole list for the owner service, and for a scoped worker of one project the list inside it and `key_not_readable`, without a key or project name, for a list over both, also after an item listed first has moved to the other project.

Page tests, failing today: `ui/tests/lists.spec.ts` "shows exactly the keys and titles of the list", "sends the shown hash with the answer" and "a list changed meanwhile is shown anew and nothing is saved" (409).

## Non-goals

No other way to clear the mark, no parsing of text, no lift from a decision record, no door or button for agents (LIFT-GATE-DOORS).

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Only the router sets the list, of existing items, and a caller reads it only with read access to every key. | X1 X8 |
| B2 | E3 | A list or question changed after the answer lifts nothing. | X2 |
| B3 | E3 | "Some" and free text lift nothing. | X3 |
| B4 | E3 | Every other wrong case is refused with its cause. | X4 X7 |
| B5 | E3 | One event per item, none on a second run, integrity holds. | X5 |
| B6 | E2 E4 | The page shows exactly the list and the answer keeps its hash. | X6<br>judged E4: the check format takes no TypeScript test / the named page tests pass / `npm --prefix ui run check` |

The card's `check_cmd` passes. Live: `evidence_after_deploy`.
