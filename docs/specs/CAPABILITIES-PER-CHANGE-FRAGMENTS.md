# CAPABILITIES-PER-CHANGE-FRAGMENTS

- plan_source. Keeper digest for `plangraph:CAPABILITIES-PER-CHANGE-FRAGMENTS` as carried by the previous revision of this file at commit 95fe7bf80 (SHA-256 4b8496e5f5138e79d8e694e3b1d7be20d10fa801a4afc0310203d14bf7ec3b97), amended by the decisions of attended-impl-1136 in fix rounds capg-1136 and caph-1136.
- base commit. b9d96bd833d15680ea720e613a9b230904aebda8
- card SHA-256. d95c577dd426f0720622915a4991df480cb4cc1284286ea786470d0c1937c953
- tree SHA-256. a22b32cb9497c0486287d3651e418b3d7db8e7eca087482f48361687e9085fe1
- evidence_after_deploy. Two pull requests that each add a fragment merge without a conflict on the registry, and the gate refuses a table that two files declare and a `capabilities.toml` that comes back.

## Objective

Keep the capability declarations in one fragment per table owner, so that two pull requests that declare capabilities do not edit the same file.

Reason: two open pull requests block each other on `capabilities.toml` almost every time, and each conflict costs a full CI run.

## Decision

This batch changes the place of the declarations and keeps their form. attended-impl-1136 decided this in fix round capg-1136. In fix round caph-1136 attended-impl-1136 took out the help for a returning `capabilities.toml`: the gate refuses the file and the documentation gives the steps.

- A table stays a quoted command with a `documentation` field. The parsed content is unchanged.
- There is no base file. `capabilities.toml` is deleted and `capabilities.d/` is the whole registry.
- `[mcp_tools]` lives in one fragment, `capabilities.d/B9A-CAPABILITY-GATE-AND-DECISIVE-DUPLICATES.toml`. The registry has no such table at the base commit, so this batch creates no file for it.
- The typed `[[capability]]` form with canonical entry-point IDs is a later step of B9A-CAPABILITY-GATE-AND-DECISIVE-DUPLICATES. It comes with that item's reader, which is not on main.

## Entry points

- E1. `pg_policy::capability_registry::load`, the one loader.
- E2. `pg-policy --check-changelog-docs`, which loads the registry of the committed head in CI and preflight.

## Behaviour

A change that declares a capability adds `capabilities.d/<ITEM>.toml`, named after its keeper item, or edits the fragment that holds the table. `<ITEM>` follows the keeper item key rule and does not start with a dot.

`capabilities.toml` does not exist. When a commit range brings it back, the gate refuses with "capabilities.toml is gone: put each table of your change into capabilities.d/<ITEM>.toml and delete the file (docs/ci-gate.md)". It reads nothing from the file and gives no advice about single tables. `docs/ci-gate.md` gives the steps for a branch that still has it.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Fragments merge in path order whatever the input order. | X1 |
| B2 | E1 E2 | A table or key declared twice is refused and both files are named, `mcp_tools` included. With `--warn-only` the gate only prints it. | X2 X3 |
| B3 | E2 | A head that holds `capabilities.toml`, whatever it is or holds, is refused with that one sentence. A range that deletes it again passes. | X4 X5 |
| B4 | E1 E2 | Only regular UTF-8 TOML files with an item name are accepted. Links and submodules are refused without being read. Each refusal is an ordinary finding. | X6 X7 X8 |
| B5 | E1 | `[mcp_tools]` in any other fragment is refused and its home is named. | X9 |
| B6 | E2 | The result is the same from a subdirectory, with inherited Git variables set and with replacement objects present. A Git call without arguments is an error. | X10 X11 X12 |
| I1 | E1 | The migration keeps the parsed content of the old file. | judged: a standing comparison would refuse a later edit of a declaration and needs history that shallow checkouts lack / the tables of `capabilities.d/` at the migration commit equal the parse of `capabilities.toml` at the base commit, plus only the table this item adds / `git show` of both revisions, recorded in the status file of the change |

## Tests

- X1. E1, changed. cargo target capability_registry::fragments_merge_in_any_input_order. Asserts B1's merge.
- X2. E1, changed. cargo target capability_registry::a_second_declaration_names_both_files. Asserts B2's two names.
- X3. E2, changed. cargo target capability_registry::a_committed_duplicate_fails_and_only_warns_when_asked. Asserts B2's exit codes.
- X4. E2, changed. cargo target capability_registry::a_returning_old_file_is_refused_whatever_it_holds. Asserts B3's one refusal.
- X5. E2, changed. cargo target capability_registry::deleting_the_returned_file_passes. Asserts B3's passing deletion.
- X6. E1, changed. cargo target capability_registry::unreadable_and_misplaced_sources_are_refused_by_path. Asserts B4's name rule.
- X7. E2, changed. cargo target capability_registry::links_and_submodules_are_refused_without_being_read. Asserts B4's mode rule.
- X8. E2, changed. cargo target capability_registry::invalid_utf8_is_a_finding_like_any_other. Asserts B4's ordinary finding.
- X9. E1, changed. cargo target capability_registry::mcp_tools_has_one_home_fragment. Asserts B5's refusal.
- X10. E2, changed. cargo target capability_registry::a_subdirectory_reads_the_same_tree. Asserts B6's subdirectory result.
- X11. E2, changed. cargo target capability_registry::inherited_git_controls_and_replacements_change_nothing. Asserts B6's cleaned environment.
- X12. E2, changed. cargo target capability_registry::a_git_call_without_arguments_is_an_error. Asserts B6's error.

## Non-goals

A change of the table form, a base file, help for a returning `capabilities.toml`, the B9A obligation and coverage checks, and the discovery of public commands.

## Dispatch prerequisites

- Held at dispatch false
