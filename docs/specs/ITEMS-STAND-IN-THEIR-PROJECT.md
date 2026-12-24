# ITEMS-STAND-IN-THEIR-PROJECT

- plan_source. keeper item plangraph:ITEMS-STAND-IN-THEIR-PROJECT. Source digest SHA-256 540e9ad4d4fe197a7246a21bfa5bd8d248103d2aeeaa1824bc05ffcc7224f62c (of the item's block in the writer brief).
- base commit. 91f6ece84f1b16457aff367514f3404ef5641f70
- card SHA-256. 121dbe6569b10c3c4365044863bf317963da173b63e45297f4489cb3ddf32861
- tree SHA-256. ae98f110d930981546bbcf97c3d57b6188889ceeca60c892dd156f34fe7bd429
- evidence_after_deploy. `plangraph projects strays --terms <file> --plan <file> --project plangraph` exits 0; the list of moved items with one reason each is recorded as evidence on this item.

## Dispatch prerequisites

- Item plangraph:ITEMS-STAND-IN-LOGICAL-GROUPS
- Held at dispatch false

## Objective

No open item of another project stays in plangraph, and a new one that names only services of another project is refused.

## Decision sources

Moving is built: `rehome(key, new_project)` creates the item in the new project with `rehomed_from` in its history, re-points the dependent edges, cancels the old one and keeps an alias (`docs/KEEPER.md`, row `rehome`; `pg rehome`). Nothing lists candidates, and a create checks no words. ITEMS-STAND-IN-LOGICAL-GROUPS builds the create hook `create_gate`.

Decided:

1. **Terms file**, private, TOML: `[projects.<name>] terms = [..]`, the names of the services that belong to a project. The project's own name counts as a term. Nothing from it is committed; the tests use invented names.
2. **The rule** (`strays.rs`, used by both the command and the hook): in title, description and done criteria, matched as whole words ignoring case, a text is a stray when it holds a term of another project and none of its own.
3. **At create**, `create_gate` refuses a stray with code `wrong_project`, naming the matched words and the project they belong to. This is the "ask": a line `Stays here because: <reason>` in the description lets it pass. The same for the dry run. No `project_terms_file` in the Keeper configuration means no check; an unreadable file refuses nothing and is logged once.
4. **The list**: `plangraph projects strays --terms FILE --plan FILE [--project NAME] [--json]` prints per open stray one line `key | suggested project | words | the first line of its Why`, and exits 1 when any stands. Items with the override line are left out.
5. **The move** uses the existing `rehome` by the router, one item at a time, after a person has read the list. A claimed or in-review item is released or landed first. The record is the printed list with the reason per item, attached as evidence to this item; it is not committed, because it names private projects. The three items the source names (OS-53, OS-179, OS-231) are read first.

## State and ownership

The operator owns the terms file; the Keeper reads it at each create. The command changes nothing.

## Call paths

- E1. A create through the Keeper (also the dry run).
- E2. `plangraph projects strays`.

## Reuse

`rehome`, the `create_gate` hook, the plan reader of `phases.rs`.

## Tests

- X1. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::create_gate::tests::a_stray_is_refused_unless_it_says_why_it_stays. Asserts B1's refusal, words, override and missing file.
- X2. E2, changed. cargo target plangraph-cli::strays::tests::only_text_with_foreign_terms_alone_is_a_stray. Asserts B2's whole words, own terms and override.
- X3. E2, changed. cargo target plangraph-cli::strays::tests::the_list_has_one_line_per_open_stray_and_fails_while_one_stands. Asserts B2's lines and exit status.

## Non-goals

No automatic move, no change to `rehome`, no guess from anything but the listed terms, no move of finished items.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A new item naming only another project's services is refused until it says why it stays. | X1 |
| B2 | E2 | Every open stray is listed with its suggested project. | X2 X3 |

The card's `check_cmd` passes. Live: the operator writes the terms file, adds `project_terms_file` to the Keeper configuration, runs the list, moves the items with `pg rehome`, then `evidence_after_deploy`.
