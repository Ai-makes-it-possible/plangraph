# DERIVED-OUTPUTS-REGENERATED-AFTER-SOURCE-EDIT

- plan_source. Supplied item plangraph:DERIVED-OUTPUTS-REGENERATED-AFTER-SOURCE-EDIT, priority 8, review tier high. SHA-256 cdb26d7a3ff5947f513aede057da580d411726cb630ff7e9504dcb63980dbdbe of the Markdown from Objective through Open questions.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. 8e9880a1b1b949f25b0db287e4901c9d8dd7b3079765078c0195ea092c253d9e
- tree SHA-256. e1f731574db7695d143b16a164382b5339b751559825aef55afc15bc4cdd3f80
- evidence_after_deploy. Keep offline red/green guard and merge-helper evidence and one registered-report regeneration receipt from the owning pipeline after authorized integration.

## Objective

Run the registered regeneration command when generated outputs are stale, and refuse stale output at the writer and merge boundaries.

## Decision sources

`skills/experiment-pages/SKILL.md` identifies generated numbers.json. The report registration, paths and command require the owning checkout. `tools/merge_batch_build.py::policy_runner` already delegates policy work to Rust before building the train. The plan requires a real report and merge helper wiring in this item.

Fetched main 43b11372 retains the merge helper and policy entry points. The incident report is outside the authorized correction inputs.

## State and ownership

Use one versioned registry per owning repository. Example `{"version":1,"outputs":[{"output":"reports/example/numbers.json","sources":["reports/example/README.md"],"argv":["project-report","regenerate"]}]}`. The generated JSON owns `source_sha256`, a map from exact registered path to lowercase SHA-256 of raw source bytes. Reject duplicate outputs and keys, missing or extra digest keys, malformed hashes, empty source lists and output-as-source cycles. `derived_outputs.rs` validates nonempty repository-relative slash-separated normal components and `symlink_metadata` on every component; refuse symlinks, escapes and non-regular leaves, and refuse any filesystem error. Read the manifest and argv from the protected base for merge execution, never from an unreviewed candidate. An authorized manifest addition is reviewed before automatic execution.

## Call paths

Expose `pg-policy --check-derived-outputs --cwd DIR --manifest FILE` for read-only working-tree checks and a protected-base regeneration mode. Name its exact registered argv on mismatch. The batch-writer checklist runs the owning repository’s registry from the working tree and includes the refreshed outputs in the same commit. Port the appropriate merge-helper call boundary to Rust, with the frozen Python boundary limited to one replacement call where required. Regenerate once in the isolated merge worktree before the candidate commit and full tests, verify output digests immediately, and refuse failed regeneration or changes outside the declared outputs. Register the originating report and wire its real writer and merge callers in the owner checkout in this item.

- E1. Working-tree pg-policy check.
- E2. Merge-helper Rust entry point and real registration.

## Reuse

Use the existing pg-policy command dispatch and merge helper’s policy runner. One validation implementation serves check and regenerate.

## Tests

- X1. E1, changed. cargo target changelog_docs::derived_output_check_names_regeneration. Asserts B1's observable result. Directly invoke `CARGO_BIN_EXE_pg-policy --check-derived-outputs --cwd <fixture> --manifest <fixture-registry>` rather than Repo::check. Plant an uncommitted source change; assert exit and exact argv, key-set mismatch, symlink and self-source refusal.
- X2. E2, changed. cargo target derived_outputs::merge_helper_regenerates_registered_output. Asserts B2's observable result. Drive the real helper with fixture-only generator argv and a protected registry; verify resulting candidate bytes and clean recheck, plus rejected candidate registry code and generator error.

Use the card command in the implementation checkout. Record the selected test count, red on the base, and green on the implementation. Offline fixtures use synthetic inputs.

## Non-goals

Registration is required only for generated artifacts governed by a reviewed registry.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Stale source fails with its regeneration command. A fresh exact digest set passes. | X1 |
| B2 | E2 | Merge helper regenerates in the candidate tree and passes the same guard. | X2 |

## Dispatch prerequisites

- Held at dispatch true

## Open questions

Release the hold after the owner supplies the originating report’s authorized repository, source set, current guard and vetted regeneration argv, and the orchestrator pins their paths in the implementation scope. Options are supply these inputs and deliver the full outcome, or hold. Default hold.
