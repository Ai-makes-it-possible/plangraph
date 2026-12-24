# LE-WRITER-ADMISSION-CARRIES-DOCS-MAP

- plan_source. keeper item plangraph:LE-WRITER-ADMISSION-CARRIES-DOCS-MAP (coordinator lesson C66, 2026-12-03). Source digest SHA-256 9f67d6c5689e3c0aab3011f84fd7a77eccb21324c54feb5da54f0255dfc2e080 (of the item block in the writer brief).
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. d03a87228d5af1360d8fefeb0cbf1ca3c13b5872058e07194404e1a479afaa45
- tree SHA-256. e0b9ce742dc4f45ba8c39747dab67048241372a21ff8ba62ffd571bcb4d6ed12
- evidence_after_deploy. None; the CI of the pull request is the evidence. No deploy step beyond the normal host sync.

## Dispatch prerequisites

- Held at dispatch false

## Objective

`plangraph spec render KEY --strict` names each document that the docs-map gate will ask for, for the exact file paths of the write set, and the write set lacks, so the specification writer adds it before dispatch.

## Decision sources

- Built already, the "before marking the head ready" half: the commit hook refuses a missing mapped document (`rust/pg-hook/src/writer_commit.rs`, `changelog_docs::check`; test `rust/pg-hook/tests/git_install.rs::commit_refuses_missing_staged_docs_mapping`), and the head gate runs the same checker before a head is ready (`rust/pg-spawnd/src/head_gate.rs`, `check_changelog_docs.py` row). The stale-map regression of the item is covered there.
- Missing: nothing compares a specification's `write_set` with the rules.
- Decided: this item is a render diagnostic, not a launch gate. It acts in `plangraph spec render KEY --strict`, the check every specification writer runs. The automated keeper claim path reads the packet and parses the card without calling the render, so a writer can still start with a document missing; refusing it there is a separate item. The default render, the keeper and the feeder stay unchanged.
- Decided: a module-list edit owes no document (D-7594, `writer_docs_map.rs::only_edits_module_list`), and a path alone cannot show it. A specification states the intent in an optional header line `- module_list_only. <paths>`; each listed `.rs` path that exists at the base commit is left out of the first rule below. The gate still judges the real diff. It is a header line and not a card field, because the keeper refuses unknown card fields.
- Decided: the diagnostic covers exact file paths only. A write-set entry that is a directory at the base commit, ends with `/` or holds `*` or `?` names no file to judge: both rules below skip it, and the commit hook and the head gate still judge the files the writer changes.
- Decided: there is no exception line. The gate has no docs-map exception, so an admitted exception would only fail later. The "canonical exception" of the item text is not built.

## State and ownership

New `pg_worker_core::writer_docs_map::write_set_obligations(root, revision, paths, module_list_only) -> Result<Vec<String>, String>` in `writer_docs_map.rs`, reading the committed rules at `revision` with the existing `read` and `glob_to_regex`:

- For each path and each rule that matches it, one of the rule's documents must be in `paths`. A per-area document counts for its shared reference as the gate counts it (`DOC_AREAS`). Missing: `<path> needs one of <docs> in write_set`.
- A path with no rule that is absent from the tree at `revision` and is a source by `writer_docs_coverage::source` (make it `pub(crate)`, mode `100644`) must come with `docs-map.d/<sha>.map` (`fragment_path(path)`) in `paths`. Missing: `<path> is new and unmapped: add <fragment> to write_set`.
- A tree with neither `docs-map.d/` nor `.docs-map` has no obligations.

## Call paths

- E1. `spec/mod.rs` `render` -> `spec/render.rs::render`. With `--strict`, after `packet::validate`, the new `spec/docs_obligations.rs` reads `cards.<id>.write_set` from the card and calls the function above with the spec's `base commit` and its `module_list_only` line in the current checkout. Any line refuses the render: `docs-map: <line>; <line>`. A base commit that the checkout cannot resolve refuses with `docs-map: base commit <sha> is not in this checkout`.

## Reuse

The rule reader, the glob and the fragment naming of the gate. No second matcher in `plangraph-cli`.

## Tests

Both tests build their repository with the helper of `rust/plangraph-cli/tests/spec_tools/prerequisites.rs` (`repo`, `scaffold`), add one `docs-map.d` rule in the base commit and edit the card.

- X1. E1, changed. cargo target spec_tools::strict_render_requires_the_mapped_document_in_the_write_set. Asserts B1's refusal: a write set with `src/a.rs`, mapped to `docs/a.md`, without that document fails and names both; with it the render passes; without `--strict` it passes as before; with `src/a.rs` named in `module_list_only` the strict render passes without the document, and a directory entry `src/` passes unjudged. Fails on the base.
- X2. E1, changed. cargo target spec_tools::strict_render_requires_a_map_fragment_for_a_new_source. Asserts B2's refusal: a new `rust/x/src/new.rs` without a rule fails and names the fragment file; adding the fragment path to the write set passes. Fails on the base.

## Non-goals

No change of the gate, of the rules, of the unmapped inventory or of existing specifications.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A strict render names every mapped document the write set lacks for its exact file paths. | X1 |
| B2 | E1 | A new unmapped source needs its map fragment in the write set. | X2 |

`docs/spec-tools.md` (under "Validate and render") and `docs/SPAWNER.md` each get the rule in one or two sentences. The card's `check_cmd` passes.
