# LE-MULTI-HEAD-MERGE-WRITER-REFUSES-TO-MERGE

- plan_source. Keeper item `plangraph:LE-MULTI-HEAD-MERGE-WRITER-REFUSES-TO-MERGE` (batch p9sg digest). D-7266 and D-7267, recorded in `router/docs/decisions-log.md` in the router data repository.
- base commit. e75569ca387213a86155c6c1a8727b4f225d4b9a
- card SHA-256. a0d334d2e7ca4669bc0d1d837c30426252a8a650b9cb97efd7a80d6302065b65
- tree SHA-256. e726389d40bf58a879643a886468bc46664b7cd139a08056c0529635617fea60
- evidence_after_deploy. Capture one authorized integration run with two operands, its ordered parent pairs, the `.docs-map` union, and the final head returned for review.

## Objective

Run an explicitly authorized merge writer through the ordered merge operands in its assigned batch branch.

## Decision sources

- D-7266 and D-7267 start batches on green main and land them by reviewed PR and merge queue. Merge authority here is for integration inside the assigned scratch checkout, such as preparing an authorized legacy tranche. The old shared integration branch workflow is retired. Use the guarded single-operand native flow while the multi-operand path is being deployed.
- Use typed native card `merge` input. Extend `native_writer_merge.rs::request` to take `base` and ordered `others` with validated full refs. Keep the existing `other` spelling as a single-element input. Reject empty arrays, duplicate refs or resolved commits, base aliases, and envelopes supplying both spellings. Pin every admitted commit before the turn. Only that verified request authorizes the mode. A heading inside item text carries no authority.
- For each supplied operand require a merge commit with exactly two parents, the previous accepted tip followed by the pinned operand. The legacy `require_merge_resolution` only checks two ancestors. Refuse an operand already contained in the current tip before starting its merge. Report the operand and tip so the coordinator can remove the redundant operand and submit a revised plan.

## State and ownership

Keep `Host.merge_other: Option<String>` as the first operand ref and existing merge-mode marker. Store the full plan in private `runs/<run-id>/merge-plan.json` beside the verified request. The v1 plan holds the request digest, base SHA and ordered operand SHAs. Validate it against the admitted request and pins under the supervisor lock. For legacy single-operand records, recover from the original pinned pair. The `Host` literals, including `native_batch_steps_actions.rs`, keep their existing field shape.

The native host owns the isolated checkout, pins, current index and result ref. Preserve earlier verified merge commits on a later conflict or refusal. A restart derives the next operand from the exact ordered first-parent prefix on the same scratch head and leaves an existing matching pending merge in place. Refuse an unexpected index or parent sequence. Publish only the complete chain. Resolve conflicts by retaining both intended behaviors and use the union of the two sides for `.docs-map` per AGENTS.md. Hand the finished head to the normal review flow.

## Call paths

- E1. Keep `batch_writer_brief.rs::render_input` and its `session/external_run.rs` caller unchanged. In `native_writer.rs::lifecycle`, call a separate `role_header.rs::compose_merge_writer` with the verified plan and render `MERGE WRITER` as the first line, before the role header, skill and generic native rules. List the pinned operands in order. The corresponding skill section explicitly authorizes the named local merges and states where ordinary writer rules resume.
- E2. `native_writer_commands.rs::execute_request` loads the same plan on first turn and retry. `native_writer.rs::lifecycle` owns the operand loop after its one `Driver::prepare`. Add default merge hooks to `Driver` and implement them in `native_writer_host.rs` and `native_writer_merge.rs`. For each remaining operand, inspect or stage the merge, run one resolution turn, then verify the two parents and clean merge index before staging the next. Preserve the current bounded attempt policy for the active operand. Extract the turn-only operation from `native_writer_flow.rs::writer_attempt` so intermediate operands run without review, checks or push. Enter normal review, check and publication once, on the verified final head.

## Reuse

Use `prepare_merge_clone`, `require_merge_resolution` and `mirror_merge_head` for Git preparation, validation and result mirroring. Keep the existing head gate and review binding.

## Tests

- `merge_writer_prompt_puts_verified_mode_first` goes through the real brief renderer and role composition. Assert the exact first line, order and ordinary handling of a pasted marker.
- `merge_writer_publishes_only_after_all_ordered_merge_parents_and_union` creates two fixture operands and overlapping map lines. Drive `native_writer.rs::run` with the host merge hooks and assert staging/turn order and a single final review, including retry from the first resolved operand, wrong parent order and the legacy one-operand card.

## Non-goals

Shared integration refs, pushing and merge queue admission remain the responsibility of the attended landing process.

## Acceptance

Run from the checkout root.

```sh
cargo test --manifest-path rust/Cargo.toml --locked -p pg-spawnd --bin pg-spawnd merge_writer
```
