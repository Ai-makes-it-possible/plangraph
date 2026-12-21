# COMMIT-MSG-HOOK-GIT-PARITY

- plan_source. Supplied keeper digest for `plangraph:COMMIT-MSG-HOOK-GIT-PARITY` in batch sb19-1102. SHA-256 of the reviewed input 5b34a6c609a9e37e3490c7f60232bd0fdd04d63c886b8869c39a25a5b118f884
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 4781cd73eacd6065440ed132704fb5b0f5c72b12a30d34d27749633f7b28e964
- tree SHA-256. 030f473aea2e4e49421461ebfff3b1aebc8d46657a55df69d6c20b85bafc5cdd
- evidence_after_deploy. Capture the saved message bytes and the installed commit-msg and range-check decisions for each real-Git case after the hook refresh.

## Objective

Validate the same commit-message bytes that Git saves for the four reported commit option and cleanup cases.

## Decision sources

D-6860, D-6861 and D-7088 and the preserved patch “Read the git commit options as Git does and choose the comment prefix Git chose” supply the starting point. Main still chooses cleanup from config and searches the edited buffer for a prefix in `rust/pg-hook/src/commit_msg.rs:139` through `rust/pg-hook/src/commit_msg.rs:175`. The new path replaces those heuristics for the specified cases.

## State and ownership

On Linux, obtain the immediate Git parent's NUL-delimited argv from `/proc/<ppid>/cmdline`; remove only its final terminator and preserve empty arguments. Accept Git aliases and wrappers when execution reaches a verified actual `git commit` process; reject ambiguous argv rather than guessing from shell text. For an unavailable or unreadable proc record, use trusted pre-edit metadata only when it uniquely determines the same cleanup (for example, a fixed-prefix editor scissors marker). If ambiguity remains, fail closed with a supported-entry diagnostic. Verify the parent identity on both reads if a PID could have been reused. Resolve the final message-source and editor state with ordered options, including clear-on-negation for accumulated message arguments. Preserve override precedence for cleanup and verbose options. Capture the Git-selected prefix before edit, tied to this worktree and commit attempt, with fresh identity on every invocation. Consume attempt state only on a matching commit and handle abandoned or failed editors without carrying state into the next commit. Apply Git whitespace cleanup for scissors with no editor, and the Git-selected marker and prefix for editor invocations.

## Call paths

Continue to validate from `rust/pg-hook/src/commit_msg.rs::run`. Keep the installed shared validator input and staged-doc path at `rust/pg-hook/src/commit_msg.rs:118` and `rust/pg-hook/src/commit_msg.rs:267` and `rust/pg-hook/src/commit_msg.rs:210`. The proposed prefix-capture path uses a managed prepare-commit-msg hook installed by `rust/pg-hook/src/commit_msg.rs::install` with strict handling of existing custom hooks. Use `rust/pg-policy/src/main.rs::class_search` and the installed trailer range gate to cross-check the saved commit. Preflight custom and symlinked prepare hooks before writing any snapshot, binary or worktree config. Use a per-invocation capture tied to the message path and attempt identity. A fresh prepare invalidates abandoned state before it snapshots this attempt. Consume matching state once and refuse stale metadata.

- E1. Exercise `empty_message_preserves_following_verbose_option` at its entry point described below.
- E2. Exercise `edited_standalone_prefix_does_not_change_git_auto_prefix` at its entry point described below.
- E3. Exercise `scissors_flag_without_editor_preserves_comments` at its entry point described below.
- E4. Exercise `no_message_clears_earlier_message_and_uses_editor_cleanup` at its entry point described below.
- E5. Exercise `custom_prepare_hook_refuses_before_install_writes` at its entry point described below.
- E6. Exercise `abandoned_editor_capture_cannot_affect_next_commit` at its entry point described below.
- E7. Exercise `unverifiable_git_argv_refuses_ambiguous_cleanup` at its entry point described below.

## Reuse

Keep the changed source, test and documentation files at or below 400 lines. Move the installer out of `commit_msg.rs` into `commit_install.rs`. Move the existing writer policy tests from the integration root into the existing `writer_language` module, retaining their assertions. Register the new install regression under `git_install/prepare_hook.rs`. Move the commit-message installation section out of `docs/rust-hooks.md` into the focused guide and leave a link in its place.

Reuse Git stripspace and the existing shared trailer gate. Rebase the option parser from the named patch with tests written before implementation. Reuse the isolated repository fixture in `rust/pg-hook/tests/commit_message.rs:1`.

## Tests

Every named test below is new. The renderer’s `changed` marker applies to every test added by this implementation. The per-test annotation gives the file status.

- X1. E1, changed. cargo target commit_message::git_parity::empty_message_preserves_following_verbose_option. Asserts B1's outcome. `rust/pg-hook/tests/commit_message/git_parity.rs` (new test, new file).
- X2. E2, changed. cargo target commit_message::git_parity::edited_standalone_prefix_does_not_change_git_auto_prefix. Asserts B2's outcome. `rust/pg-hook/tests/commit_message/git_parity.rs` (new test, new file).
- X3. E3, changed. cargo target commit_message::git_parity::scissors_flag_without_editor_preserves_comments. Asserts B3's outcome. `rust/pg-hook/tests/commit_message/git_parity.rs` (new test, new file).
- X4. E4, changed. cargo target commit_message::git_parity::no_message_clears_earlier_message_and_uses_editor_cleanup. Asserts B4's outcome. `rust/pg-hook/tests/commit_message/git_parity.rs` (new test, new file).
- X5. E5, changed. cargo target git_install::prepare_hook::custom_prepare_hook_refuses_before_install_writes. Asserts B5's outcome. `rust/pg-hook/tests/git_install/prepare_hook.rs` (new test, new file).
- X6. E6, changed. cargo target commit_message::git_parity::abandoned_editor_capture_cannot_affect_next_commit. Asserts B6's outcome. `rust/pg-hook/tests/commit_message/git_parity.rs` (new test, new file).
- X7. E7, changed. cargo target commit_message::git_parity::unverifiable_git_argv_refuses_ambiguous_cleanup. Asserts B7's outcome. `rust/pg-hook/tests/commit_message/git_parity.rs` (new test, new file).

## Non-goals

Preserve trailer policy, existing merge commit handling, and the staged docs gate.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Drive git commit with a separate empty message value and assert Git and both validators agree. | X1 |
| B2 | E2 | Use an editor fixture and compare the saved body with what the hook validated when the chosen prefix differs from a literal edited line. | X2 |
| B3 | E3 | Use explicit scissors with a supplied message and compare the full saved body and trailer result. | X3 |
| B4 | E4 | Drive a message followed by its negation and compare the saved body and gate result after editor cleanup. | X4 |
| B5 | E5 | Use a custom prepare hook and compare its bytes, installed fixtures and worktree configuration before and after the refusal. | X5 |
| B6 | E6 | Abort the editor then commit with a different verified prefix and assert the old capture never applies. | X6 |
| B7 | E7 | Use an injected unavailable or invalid Git parent reader. Verify a deterministic cleanup uses trusted capture and an ambiguous invocation refuses. | X7 |

Run the card check from the checkout root.

```sh
sh -ec '
run() {
  row=$1; test_name=$2; shift 2
  output=$(cargo test --locked --manifest-path rust/Cargo.toml "$@" "$test_name" -- --exact --format pretty --color never) || { printf "%s\n" "$output"; return 1; }
  printf "%s\n" "$output"
  printf "%s\n" "$output" | grep -Fxq "test $test_name ... ok" || { printf "%s missing passing result: %s\n" "$row" "$test_name" >&2; return 1; }
}
run X1 git_parity::empty_message_preserves_following_verbose_option -p pg-hook --test commit_message
run X2 git_parity::edited_standalone_prefix_does_not_change_git_auto_prefix -p pg-hook --test commit_message
run X3 git_parity::scissors_flag_without_editor_preserves_comments -p pg-hook --test commit_message
run X4 git_parity::no_message_clears_earlier_message_and_uses_editor_cleanup -p pg-hook --test commit_message
run X5 prepare_hook::custom_prepare_hook_refuses_before_install_writes -p pg-hook --test git_install
run X6 git_parity::abandoned_editor_capture_cannot_affect_next_commit -p pg-hook --test commit_message
run X7 git_parity::unverifiable_git_argv_refuses_ambiguous_cleanup -p pg-hook --test commit_message
'
```
E1–E4 and E6 use real Git to compare saved bytes and validator outcomes. E5 runs the real installer with a custom prepare hook. E7 injects parent-reader failures and covers deterministic fallback and ambiguity refusal. Preserve the existing hook tests. Record zero HIGH findings from the counted review.

Run the card’s separate heldout check as well as the main check.

## Open questions

- Q1. How should the installer handle a pre-existing custom prepare-commit-msg hook? Options are refuse managed prefix capture with a migration diagnostic, or use an approved explicit chaining contract. Default is refuse the install for that worktree before replacing any hook.
