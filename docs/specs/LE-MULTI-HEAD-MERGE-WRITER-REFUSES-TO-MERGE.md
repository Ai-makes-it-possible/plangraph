# LE-MULTI-HEAD-MERGE-WRITER-REFUSES-TO-MERGE

- plan_source. Keeper item `plangraph:LE-MULTI-HEAD-MERGE-WRITER-REFUSES-TO-MERGE` (batch p9sg digest). D-7266 and D-7267, recorded in `router/docs/decisions-log.md` in the router data repository.
- base commit. e75569ca387213a86155c6c1a8727b4f225d4b9a
- card SHA-256. 88c8a973305eea090e828a21f3b5f98f5c2aba7580ac93d6c4922734e83591b1
- tree SHA-256. 930aacdb717c640a137ea8a0c5858741b41f93a902b7027b78f5953abf14ef64
- evidence_after_deploy. Capture one authorized integration run with two operands, its ordered parent pairs, the `.docs-map` union, and the final head returned for review.

## Objective

Run an explicitly authorized merge writer through the ordered merge operands in its assigned batch branch.

## Decision sources

- D-7266 and D-7267 start batches on green main and land them by reviewed PR and merge queue. Merge authority here is for integration inside the assigned scratch checkout, such as preparing an authorized legacy tranche. The old shared integration branch workflow is retired. Use the guarded single-operand native flow while the multi-operand path is being deployed.
- Use typed native card `merge` input. Extend `native_writer_merge.rs::request` to take `base` and ordered `others` with validated full refs. Keep the existing `other` spelling as a single-element input. Reject empty arrays, duplicate refs or resolved commits, base aliases, and envelopes supplying both spellings. Pin every admitted commit before the turn. Only that verified request authorizes the mode. A heading inside item text carries no authority.
- For each supplied operand require a merge commit with exactly two parents, the previous accepted tip followed by the pinned operand. The legacy `require_merge_resolution` only checks two ancestors. Refuse an operand already contained in the current tip before starting its merge. Report the operand and tip so the coordinator can remove the redundant operand and submit a revised plan.

## State and ownership

The native host owns the isolated checkout, pins, current index and result ref. Preserve earlier verified merge commits on a later conflict or refusal. A restart derives the next operand from the exact ordered first-parent prefix on the same scratch head and leaves an existing matching pending merge in place. Refuse an unexpected index or parent sequence. Publish only the complete chain. Resolve conflicts by retaining both intended behaviors and use the union of the two sides for `.docs-map` per AGENTS.md. Hand the finished head to the normal review flow.

## Call paths

- E1. At `batch_writer_brief.rs::render_input` and `role_header.rs::compose`, pass the verified merge mode from the native request and render `MERGE WRITER` as the first line, before the role header, skill and generic native rules. List the pinned operands in order. The corresponding skill section explicitly authorizes the named local merges and states where ordinary writer rules resume.
- E2. Have `native_writer_commands.rs::execute_request` use the same merge plan on first turn and retry. Extend `native_writer_host.rs` checkout and `native_writer_merge.rs::prepare_merge_clone` to stage one operand at a time. Before advancing, run the parent check and verify the index has no unmerged entries.

## Reuse

Use `prepare_merge_clone`, `require_merge_resolution` and `mirror_merge_head` for Git preparation, validation and result mirroring. Keep the existing head gate and review binding.

## Tests

- `merge_writer_prompt_puts_verified_mode_first` goes through the real brief renderer and role composition. Assert the exact first line, order and ordinary handling of a pasted marker.
- `merge_writer_publishes_only_after_all_ordered_merge_parents_and_union` creates two fixture operands and overlapping map lines. Exercise native host preparation and publication, including retry from the first resolved operand, wrong parent order and the legacy one-operand card.

## Non-goals

Shared integration refs, pushing and merge queue admission remain the responsibility of the attended landing process.

## Acceptance

Run from the checkout root.

```sh
cargo test --manifest-path rust/Cargo.toml --locked -p pg-spawnd --bin pg-spawnd merge_writer
```
