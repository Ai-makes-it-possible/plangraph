# ITEMS-STAND-IN-THEIR-PROJECT

- plan_source. keeper item plangraph:ITEMS-STAND-IN-THEIR-PROJECT. Source digest SHA-256 540e9ad4d4fe197a7246a21bfa5bd8d248103d2aeeaa1824bc05ffcc7224f62c (of the item's block in the writer brief).
- base commit. 91f6ece84f1b16457aff367514f3404ef5641f70
- card SHA-256. 7b89d223fa875533ad5d96431ca597075f4eeee898459b73b51e8fe514176b2a
- tree SHA-256. 67241de58ae632745ef9c18b44b517905dbd2ba336bfef35156d765dba646c20
- evidence_after_deploy. `plangraph projects strays --terms <file> --plan <file> --project plangraph` exits 0, and a dry-run create that names only another project's service is refused; the list of moved items with one reason each is recorded as evidence on this item.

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
3. **At create**, `create_gate` refuses a stray with code `wrong_project`, naming the matched words and the project they belong to. This is the "ask": a line `Stays here because: <reason>` in the description lets it pass. The same for the dry run. No `project_terms_file` in the Keeper configuration means no check; a named file that cannot be read or parsed refuses the create with the retryable code `terms_unavailable`, so a stray is never admitted by a read error.
4. **The list**: `plangraph projects strays --terms FILE --plan FILE [--project NAME] [--json]` prints per open stray one line `key | suggested project | words | the first line of its Why`, and exits 1 when any stands. When the words belong to several projects, or a word is listed by several, the second field is `choose: A, B` (sorted) and the person picks. `--project NAME` keeps the strays that stand in NAME now, whatever is suggested for them. Items with the override line are left out.
5. **The move** uses the existing `rehome` by the router, one item at a time, after a person has read the list. A claimed or in-review item is released or landed first. The hook of ITEMS-STAND-IN-LOGICAL-GROUPS gives a moved item `UPKEEP` when its phase is unknown at the destination; the person then edits it to the right phase. The record is the printed list with the reason per item, attached as evidence to this item; it is not committed, because it names private projects. The three items the source names (OS-53, OS-179, OS-231) are read first.

## State and ownership

The operator owns the terms file; the Keeper reads it at each create. The command changes nothing.

## Call paths

- E1. A create through the Keeper (also the dry run).
- E2. `plangraph projects strays`.

## Reuse

`rehome`, the `create_gate` hook, the plan reader of `phases.rs`.

## Tests

The card's `check_cmd` fails when a Keeper test is skipped for want of a database.

- X1. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::create_gate::tests::a_stray_is_refused_unless_it_says_why_it_stays. Asserts B1's refusal, words, override, the unconfigured case and `terms_unavailable`.
- X2. E2, changed. cargo target plangraph-cli::strays::tests::only_text_with_foreign_terms_alone_is_a_stray. Asserts B2's whole words, own terms, override and a word of two projects.
- X3. E2, changed. cargo target plangraph-cli::strays::tests::the_list_has_one_line_per_open_stray_and_fails_while_one_stands. Asserts B2's lines, the `choose:` field, exit status, and that `--project` fails while a stray of that project stands and ignores strays of others.
- X4. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::create_gate::tests::a_moved_item_stands_in_a_phase_of_its_new_project. Asserts B1's moved item, driven through `rehome`, stands in a group.

## Non-goals

No automatic move, no change to `rehome`, no guess from anything but the listed terms, no move of finished items.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A new item naming only another project's services is refused until it says why it stays, and a moved item stands in a phase there. | X1 X4 |
| B2 | E2 | Every open stray is listed with its suggested project. | X2 X3 |

The card's `check_cmd` passes. Live: the operator writes the terms file, adds `project_terms_file` to the Keeper configuration, runs the list, moves the items with `pg rehome`, then `evidence_after_deploy`.
