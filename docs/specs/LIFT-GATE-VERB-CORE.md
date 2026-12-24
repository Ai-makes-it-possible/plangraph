# LIFT-GATE-VERB-CORE

- plan_source. keeper item plangraph:LIFT-GATE-VERB-CORE. Source digest SHA-256 51d9000115f1f3258f8e6cdb8b364dd98329b82a628912e6d9f40b88173f88e6 (of the item's block in the writer brief).
- base commit. 91f6ece84f1b16457aff367514f3404ef5641f70
- card SHA-256. ff8ce7631c9bd521143bc4653ff9687a8cdf2edd01ea630d9eac0689a49f7b7f
- tree SHA-256. fa44e9785488d85cfc4436806861d877da1a032bd4018bf7b51388c186fc6dbe
- evidence_after_deploy. After the owner's yes on the page, `plangraph keeper --as router lift --answer SEQ` prints every key of the list of Q-MARKS-OFF-27-TASKS, and those items read `operator=false`.

## Dispatch prerequisites

- Item plangraph:PG-ANSWER-EDGE-LIVE
- Held at dispatch false

## Objective

A router command takes the owner's mark off exactly the items the owner freed by an answer on the page.

## Decision sources

D-7571 and D-7578: the lift rests on the owner's own answer, never on a decision row. At the base: answers are keeper messages of `owner-web` (`owner_web/store.rs`, `AnswerBody`); `operator` is an item column that the Python fold takes from `kind_set` events (`events.py`); Rust adds Keeper verbs and Store transactions as `python/review_return.rs` does.

Decided:

1. **The list field** is a Keeper table `lift_lists` (created by Rust if absent): `key` (the question item), `option_id` (the option that lifts, one of the item's choices), `keys` (ordered, 1 to 200, distinct, existing items). The router writes it with `lift-list QUESTION --option ID KEY...`; writing again replaces it; an empty list removes it. `lift_list` reads it.
2. **Its hash** is SHA-256 of the option id and the keys joined by U+001F. The owner service sends with the state, per question with a list, `{option, sha256, items: [{key, title}]}`; the page shows exactly these and returns `lift_shown` with the answer. Another hash than the current one is answered 409 like a changed question. The stored answer carries `lift_sha256`.
3. **The command** `lift --answer SEQ [KEY...]` is router only. In one Store transaction it checks, in this order, and refuses with the named cause: `not_owner` (row not posted by `owner-web` or login not the Keeper's `[lift] owner_login`), `replaced` (a later answer is in effect, by the chain rule of the owner service, shared as one function), `withdrawn` (question cancelled or list removed), `no_list`, `list_changed` (stored hash differs), `other_option` (chosen options are not exactly the lifting option), `has_text` (the answer holds free text), `not_in_list` (a named KEY), `unknown_key`. Any refusal changes nothing. Without keys the whole list is taken.
4. **The effect** per open item with `operator=true`: `operator=false` and one `kind_set` event `{kind, was, wait, operator: false, answer_seq}` with the current kind and wait. The existing fold and integrity check read it, so neither changes. An item already unmarked gets no event; a done or cancelled item is skipped and printed.
5. **"Some"** is a different option and lifts nothing: a session writes the remaining list as a new question, and the owner confirms it with one click.
6. Without `[lift]` in the Keeper configuration the verbs are not registered.
7. **Release order**: every computer running `plangraph owner` first, then the service, then the page, then the Keeper with the verbs, because an older program cannot read an answer with `lift_sha256`. Merge only with the GO of the overseer.

## State and ownership

The Keeper owns the list and the effect. The owner service only shows the list and stores the hash. No second copy of the list exists.

## Call paths

- E1. `lift-list` and `lift_list`.
- E2. `GET state` and `POST answer` of the owner service.
- E3. `lift --answer SEQ`.
- E4. The question page.

## Reuse

The verb registration and transaction of `review_return.rs`, `store.rs::in_effect` and its chain rule, the router write path `site/keeper_as/router_write.rs`, the `shown` check of `requests.rs::answer`.

## Tests

The Keeper tests start a test Keeper with the hooks and follow the skip rule of the other database tests.

- X1. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::lift::tests::only_the_router_writes_a_list_of_existing_items. Asserts B1's refusals and replacement.
- X2. E3, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::lift::tests::a_list_edited_after_the_answer_lifts_nothing. Asserts B2's `list_changed`.
- X3. E3, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::lift::tests::some_and_free_text_lift_nothing. Asserts B3's `other_option` and `has_text`.
- X4. E3, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::lift::tests::each_wrong_answer_is_refused_with_its_cause. Asserts B4's other causes and unchanged items.
- X5. E3, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::lift::tests::one_event_per_item_and_integrity_holds. Asserts B5's events, second run and `verify_integrity`.
- X6. E2, changed. cargo target plangraph-cli::owner_web::lists::the_state_shows_the_list_and_the_answer_stores_its_hash. Asserts B6's items, 409 and `lift_sha256`.

Page test, failing today: `ui/tests/lists.spec.ts` "shows exactly the keys and titles of the list".

## Non-goals

No other way to clear the mark, no parsing of text, no lift from a decision record, no door or button for agents (LIFT-GATE-DOORS).

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Only the router sets the list, of existing items. | X1 |
| B2 | E3 | A list edited after the answer lifts nothing. | X2 |
| B3 | E3 | "Some" and free text lift nothing. | X3 |
| B4 | E3 | Every other wrong case is refused with its cause. | X4 |
| B5 | E3 | One event per item, none on a second run, integrity holds. | X5 |
| B6 | E2 E4 | The page shows exactly the list and the answer keeps its hash. | X6<br>judged E4: the check format takes no TypeScript test / the named page tests pass / `npm --prefix ui run check` |

The card's `check_cmd` passes. Live: `evidence_after_deploy`.
