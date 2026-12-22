# CAPABILITIES-PER-CHANGE-FRAGMENTS

- plan_source. Keeper digest for `plangraph:CAPABILITIES-PER-CHANGE-FRAGMENTS` as carried by the previous revision of this file at commit 95fe7bf80 (SHA-256 4b8496e5f5138e79d8e694e3b1d7be20d10fa801a4afc0310203d14bf7ec3b97), amended by the decision of attended-impl-1136 in fix round capg-1136.
- base commit. b9d96bd833d15680ea720e613a9b230904aebda8
- card SHA-256. d95c577dd426f0720622915a4991df480cb4cc1284286ea786470d0c1937c953
- tree SHA-256. 8445eda757a1a21f6e97f580db91d3e0a6449bdedcc7b63499549ee3b1b57349
- evidence_after_deploy. Two pull requests that each add a fragment merge without a conflict on the registry, and the gate refuses a table that two files declare.

## Objective

Keep the capability declarations in one fragment per table owner, so that two pull requests that declare capabilities do not edit the same file.

Reason: two open pull requests block each other on `capabilities.toml` almost every time, and each conflict costs a full CI run.

## Decision

This batch changes the place of the declarations and keeps their form. attended-impl-1136 decided this in fix round capg-1136.

- A table stays a quoted command with a `documentation` field. The parsed content is unchanged.
- There is no base file. `capabilities.toml` is deleted and `capabilities.d/` is the whole registry.
- `[mcp_tools]` lives in one fragment, `capabilities.d/B9A-CAPABILITY-GATE-AND-DECISIVE-DUPLICATES.toml`. The registry has no such table at the base commit, so this batch creates no file for it.
- The typed `[[capability]]` form with canonical entry-point IDs is a later step of B9A-CAPABILITY-GATE-AND-DECISIVE-DUPLICATES. It comes with that item's reader, which is not on main.

## Entry points

- E1. `pg_policy::capability_registry::load`, the one loader.
- E2. `pg-policy --check-changelog-docs`, which loads the registry of the committed head in CI and preflight.

## Behaviour

A change that declares a capability adds `capabilities.d/<ITEM>.toml`, named after its keeper item, or edits the fragment that holds the table. `<ITEM>` follows the keeper item key rule and does not start with a dot.

A branch that started before the fragments may still bring `capabilities.toml`. The gate accepts its tables that no fragment declares and prints, per table, the fragment to move it to: the `Plan-Item` or `Plan-Item-Part` trailer of the commit that last wrote the table's header line. Without exactly one valid item on that commit it names the commit and its items, and leaves `<ITEM>` to the reader.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Fragments and unclaimed tables of the old file merge in path order whatever the input order. | X1 |
| B2 | E1 E2 | A table or key declared twice is refused and both files are named. With `--warn-only` the gate only prints it. | X2 X3 |
| B3 | E2 | A returning `capabilities.toml` with new tables passes, and the output names the fragment for each and the command that removes the file. | X4 X5 X6 |
| B4 | E2 | A repeated table of the old file is refused and the output says whether the two copies differ. A file that cannot be read gets no advice to delete it. | X7 X8 |
| B5 | E1 E2 | Only regular UTF-8 TOML files with an item name are accepted. Links and submodules are refused without being read. Each refusal is an ordinary finding. | X9 X10 X11 |
| B6 | E1 | `[mcp_tools]` in any other fragment is refused and its home is named. | X12 |
| B7 | E2 | The result is the same from a subdirectory, with inherited Git variables set and with replacement objects present. | X13 X14 |
| I1 | E1 | The migration keeps the parsed content of the old file. | judged: a standing comparison would refuse a later edit of a declaration and needs history that shallow checkouts lack / the tables of `capabilities.d/` at the migration commit equal the parse of `capabilities.toml` at the base commit, plus only the table this item adds / `git show` of both revisions, recorded in the status file of the change |

## Tests

- X1. E1, changed. cargo target capability_registry::fragments_and_unclaimed_legacy_tables_merge_in_any_input_order. Asserts B1's merge.
- X2. E1, changed. cargo target capability_registry::a_second_declaration_names_both_files. Asserts B2's two names.
- X3. E2, changed. cargo target capability_registry::a_committed_duplicate_fails_and_only_warns_when_asked. Asserts B2's exit codes.
- X4. E2, changed. cargo target capability_registry::a_returning_legacy_table_passes_and_names_its_fragment. Asserts B3's move target.
- X5. E2, changed. cargo target capability_registry::a_merge_of_main_names_the_item_that_added_each_row. Asserts B3's target after a merge.
- X6. E2, changed. cargo target capability_registry::a_commit_without_one_item_is_named_for_the_reader. Asserts B3's commit name.
- X7. E2, changed. cargo target capability_registry::an_empty_or_repeating_legacy_file_fails_only_for_the_repeat. Asserts B4's single refusal.
- X8. E2, changed. cargo target capability_registry::an_unreadable_legacy_file_is_never_advised_away. Asserts B4's missing advice.
- X9. E1, changed. cargo target capability_registry::unreadable_and_misplaced_sources_are_refused_by_path. Asserts B5's name rule.
- X10. E2, changed. cargo target capability_registry::links_and_submodules_are_refused_without_being_read. Asserts B5's mode rule.
- X11. E2, changed. cargo target capability_registry::invalid_utf8_is_a_finding_like_any_other. Asserts B5's ordinary finding.
- X12. E1, changed. cargo target capability_registry::mcp_tools_has_one_home_fragment. Asserts B6's refusal.
- X13. E2, changed. cargo target capability_registry::a_subdirectory_reads_the_same_history_and_tree. Asserts B7's subdirectory result.
- X14. E2, changed. cargo target capability_registry::inherited_git_controls_and_replacements_change_nothing. Asserts B7's cleaned environment.

## Non-goals

A change of the table form, a base file, the B9A obligation and coverage checks, and the discovery of public commands.

## Dispatch prerequisites

- Held at dispatch false
