# LIFT-GATE-VERB-CORE

- plan_source. keeper item plangraph:LIFT-GATE-VERB-CORE. Source digest SHA-256 51d9000115f1f3258f8e6cdb8b364dd98329b82a628912e6d9f40b88173f88e6 (of the item's block in the writer brief).
- base commit. 91f6ece84f1b16457aff367514f3404ef5641f70
- card SHA-256. 7d4354255cc0092f6977fcee6d55f6bd1e4ad886d03ab5af277c8949ec3161ec
- tree SHA-256. d86fd2b66123c97bbb6823b2bb60899bf13ddc4455f81339bc9e4f1b6743275e
- evidence_after_deploy. After the owner's yes on the page, `plangraph keeper --as router lift --answer SEQ` prints every key of the list of Q-MARKS-OFF-27-TASKS, and those items read `operator=false`.

## Dispatch prerequisites

- Item plangraph:PG-ANSWER-EDGE-LIVE
- Held at dispatch false

## Objective

A router command takes the owner's mark off exactly the items the owner freed by an answer on the page.

## Decision sources

D-7571 and D-7578: the lift rests on the owner's own answer, never on a decision row. At the base: answers are keeper messages of `owner-web` (`owner_web/store.rs`, `AnswerBody`); `operator` is an item column that the Python fold takes from `kind_set` events (`events.py`); Rust adds Keeper verbs and Store transactions as `python/review_return.rs` does.

Decided:

1. **The list field** is a Keeper table `lift_lists` (created by Rust if absent): `key` (the question item), `option_id` (the option that lifts, one of the item's choices), `keys` (ordered, 1 to 200, distinct, existing items), `revision` (grows with every write, never reused). The router writes it with `lift-list QUESTION --option ID KEY...`; writing again replaces it; an empty list removes it and keeps the row with no keys and a new revision. `lift_list` reads it, so the owner service needs no router right. It checks the caller's read access to the question and to each target key with `worker_policy.check_project`, the limit `show` puts on a scoped worker; one key the caller may not read refuses the whole read with `key_not_readable`, which names no key and no project. `install` adds the verb to the phase worker's `VERBS` and `ACTIONS`.
2. **Its hash** is SHA-256 of the revision, the option id and the keys joined by U+001F, so a removed and re-created list has a new hash. The owner service sends with the state, per question with a list, `{option, sha256, items: [{key, title}]}`; the page shows exactly these and returns `lift_shown` with the answer. Another hash than the current one is answered 409 like a changed question. The stored answer carries `lift_sha256`.
3. **The command** `lift --answer SEQ [KEY...]` is router only. In one Store transaction it checks, in this order, and refuses with the named cause: `not_owner` (row not posted by `owner-web` or login not the Keeper's `[lift] owner_login`), `replaced` (`answer_head` of the key's message rows, read in this transaction in the shape `GET messages` returns them, is not SEQ; the new `store.rs::answer_head(rows) -> Option<i64>` is the whole fold of `follow`, one step shared with it: `take` for a readable row, `cannot_read` for an unreadable row of the service, and no number when the row in effect cannot be read), `withdrawn` (question cancelled or list removed), `no_list` (no row was ever written), `question_changed` (the answer's `epoch` or `question_sha256` is not that of the question now, by `store.rs::stored_digest`, as `requests.rs::answer` pins them; `owner_web/mod.rs` re-exports `answer_head` and `stored_digest` to the crate, and no type of the store leaves `owner_web`), `list_changed` (stored hash differs), `other_option` (chosen options are not exactly the lifting option), `has_text` (the answer holds free text), `not_in_list` (a named KEY), `unknown_key`. The question and the list are read again inside that transaction. Any refusal changes nothing. Without keys the whole list is taken.
4. **The effect** per open item with `operator=true`: `operator=false` and one `kind_set` event `{kind, was, wait, operator: false, answer_seq}` with the current kind and wait. The existing fold and integrity check read it, so neither changes. An item already unmarked gets no event; a done or cancelled item is skipped and printed.
5. **"Some"** is a different option and lifts nothing: a session writes the remaining list as a new question, and the owner confirms it with one click.
6. Without `[lift]` in the Keeper configuration the verbs are not registered.
7. **Release order**: every computer running `plangraph owner` first, then the service, then the page, then the Keeper with the verbs, because an older program cannot read an answer with `lift_sha256`. While the Keeper answers `lift_list` with its no-route 404 (an older Keeper), the service sends no list and saves an answer as today, without `lift_sha256`; `lift` refuses such an answer. Merge only with the GO of the overseer.

## State and ownership

The Keeper owns the list and the effect. The owner service only shows the list and stores the hash. No second copy of the list exists.

## Call paths

- E1. `lift-list` and `lift_list`.
- E2. `GET state` and `POST answer` of the owner service.
- E3. `lift --answer SEQ`.
- E4. The question page.

## Reuse

The verb registration and transaction of `review_return.rs`, the fold of `store.rs::follow` (`take` and `cannot_read`), the router write path `site/keeper_as/router_write.rs`, the `shown` check of `requests.rs::answer`.

## Tests

The Keeper tests start a test Keeper with the hooks. They skip without PostgreSQL, so the card's `check_cmd` fails on the skip line: acceptance needs a database.

- X1. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::lift::tests::only_the_router_writes_a_list_of_existing_items. Asserts B1's refusals and replacement.
- X2. E3, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::lift::tests::a_list_edited_after_the_answer_lifts_nothing. Asserts B2's `list_changed`, also for a removed and identically re-created list, and `question_changed` after an edit of the question or of an option reusing its id.
- X3. E3, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::lift::tests::some_and_free_text_lift_nothing. Asserts B3's `other_option` and `has_text`.
- X4. E3, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::lift::tests::each_wrong_answer_is_refused_with_its_cause. Asserts B4's other causes and unchanged items.
- X5. E3, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::lift::tests::one_event_per_item_and_integrity_holds. Asserts B5's events, second run and `verify_integrity`.
- X6. E2, changed. cargo target plangraph-cli::owner_web::lists::the_state_shows_the_list_and_the_answer_stores_its_hash. Asserts B6's items, 409 and `lift_sha256`, and against a Keeper without the verb a state without lists and an answer saved without the hash.
- X7. E3, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::lift::tests::a_hidden_answer_lifts_nothing. Asserts B4's `replaced` for the old and the new number after the unreadable replacement of `unreadable.rs::a_row_no_program_knows_is_named_and_hides_the_older_answer`, and a lift past a row that replaced nothing.
- X8. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::lift::tests::a_list_over_two_projects_is_read_only_with_access_to_every_key. Asserts B1's whole list for the owner service, and for a scoped worker of one project the list inside it and `key_not_readable`, without a key or project name, for a list over both.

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
