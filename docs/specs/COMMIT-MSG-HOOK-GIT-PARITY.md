# COMMIT-MSG-HOOK-GIT-PARITY

plan_source. Supplied keeper digest for `plangraph:COMMIT-MSG-HOOK-GIT-PARITY` in batch sb19-1102.
base commit. `00bd13543`.
card SHA-256. `bbb1c92a54f9a7a8e2038d11fc1f6d5b07fdd539e0076f32ea73636c562af4cb`.
tree SHA-256. `351212b02f496a88ed2c9a40d4b2644fac6df05c690dea08ed5f85f9a78dd704`.
evidence_after_deploy. Capture the saved message bytes and the installed commit-msg and range-check decisions for each real-Git case after the hook refresh.

## Objective

Validate the same commit-message bytes that Git saves for the four reported commit option and cleanup cases.

## Decision sources

D-6860, D-6861 and D-7088 and the preserved patch “Read the git commit options as Git does and choose the comment prefix Git chose” supply the starting point. Main still chooses cleanup from config and searches the edited buffer for a prefix in `rust/pg-hook/src/commit_msg.rs:139` through `rust/pg-hook/src/commit_msg.rs:175`. The new path replaces those heuristics for the specified cases.

## State and ownership

Read NUL-delimited Git argv without erasing empty argument values. Resolve the final message-source and editor state with ordered options, including clear-on-negation for accumulated message arguments. Preserve override precedence for cleanup and verbose options. Capture the Git-selected prefix before edit, tied to this worktree and commit attempt, with fresh identity on every invocation. Consume attempt state only on a matching commit and handle abandoned or failed editors without carrying state into the next commit. Apply Git whitespace cleanup for scissors with no editor, and the Git-selected marker and prefix for editor invocations.

## Call paths

Continue to validate from `rust/pg-hook/src/commit_msg.rs::run`. Keep the installed shared validator input and staged-doc path at `rust/pg-hook/src/commit_msg.rs:117` and `rust/pg-hook/src/commit_msg.rs:210`. The proposed prefix-capture path uses a managed prepare-commit-msg hook installed by `rust/pg-hook/src/commit_msg.rs::install` with strict handling of existing custom hooks. Use `rust/pg-policy/src/main.rs::class_search` and the installed trailer range gate to cross-check the saved commit.

## Reuse

Reuse Git stripspace and the existing shared trailer gate. Rebase the option parser from the named patch with tests written before implementation. Reuse the isolated repository fixture in `rust/pg-hook/tests/commit_message.rs:1`.

## Tests

| ID | Test | File | Status | Entry point and expected result |
| --- | --- | --- | --- | --- |
| E1 | `empty_message_preserves_following_verbose_option` | `rust/pg-hook/tests/commit_message/git_parity.rs` | new | Drive git commit with a separate empty message value and assert Git and both validators agree. |
| B1 | `edited_standalone_prefix_does_not_change_git_auto_prefix` | `rust/pg-hook/tests/commit_message/git_parity.rs` | new | Use an editor fixture and compare the saved body with what the hook validated when the chosen prefix differs from a literal edited line. |
| B2 | `scissors_flag_without_editor_preserves_comments` | `rust/pg-hook/tests/commit_message/git_parity.rs` | new | Use explicit scissors with a supplied message and compare the full saved body and trailer result. |
| X1 | `no_message_clears_earlier_message_and_uses_editor_cleanup` | `rust/pg-hook/tests/commit_message/git_parity.rs` | new | Drive a message followed by its negation and compare the saved body and gate result after editor cleanup. |

## Non-goals

Preserve trailer policy, existing merge commit handling, and the staged docs gate.

## Acceptance

Run from the checkout root.

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p pg-hook
```

All four cases use real Git, compare saved bytes and validator outcomes, and retain existing hook tests. Record zero HIGH findings from the counted review.

## Open questions

- Q1. How should the installer handle a pre-existing custom prepare-commit-msg hook? Options are refuse managed prefix capture with a migration diagnostic, or use an approved explicit chaining contract. Default is refuse the install for that worktree before replacing any hook.
