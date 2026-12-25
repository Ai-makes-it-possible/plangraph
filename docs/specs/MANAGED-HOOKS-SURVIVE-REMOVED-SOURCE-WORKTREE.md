# MANAGED-HOOKS-SURVIVE-REMOVED-SOURCE-WORKTREE

- plan_source. `plangraph:MANAGED-HOOKS-SURVIVE-REMOVED-SOURCE-WORKTREE`, review gsg3-1155 of 2026-12-23, D-7599. SHA-256 b72b0478fb57ffb55a6244a64231266c8e90251fb2f145972436ff78124422f8 (item block of the spec brief).
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. 692d94fb2de52db4f5c1cf57183b4a4868799e31064b07700ad1148dd6eaf352
- tree SHA-256. 6a529dd3514c0ab0f97918cfac229579708b8b6e84ea5480c4289dc0e1adbec1
- evidence_after_deploy. On one host, after a new writer launch, `git config --get core.hooksPath` of its worktree names a folder under the common Git directory.

## Dispatch prerequisites

- Held at dispatch false

## Objective

A worktree made from an armed worktree keeps running the managed checks when the first one is removed. Two installs at once both succeed.

Today `managed_git_hooks.rs::install` puts the hook folder into the Git directory of one worktree and writes its absolute path. Git copies that setting into worktrees added from there. After the first one is removed, the others run no hook and a plain push goes through.

## Decision sources

- D-7599: hooks of a worktree do not depend on another worktree.
- Decided: the hook folder is `<git common dir>/pg-managed-hooks/<digest>`. The digest covers the hook version, the `commit-msg` binary, the gate file and the targets of the preserved custom hooks. It is built in a temporary folder beside it and renamed into place. An existing folder of that digest is used. No folder is deleted, because a worktree may point at it.
- Decided: the copied setting then stays valid, so a push from the second worktree runs the managed `pre-push`. A custom hook that lived in the removed worktree is gone and is skipped, as today.
- Decided: a hook folder of the old place counts as old managed hooks: its `commit-msg` and `pre-push` are not preserved as custom hooks, and the next install moves the setting to the new place.
- Decided: `extensions.worktreeConfig` is read first and written only when it is not `true`. Both config writes are tried again for up to 10 s while Git reports that it cannot lock the file. The same helper serves `commit_msg.rs::install`.
- Decided: the paths that hand a new worktree to a writer arm it themselves: the native writer and the launch do so today; `worktree::create` and `step_runner_shell::worktree` now call `writer_hooks::arm`. When arming fails, the new worktree is removed and the call fails. `arm` does nothing outside plangraph repositories.
- Decided: review seats, repo sync, the readiness probe and the release build make checkouts that neither commit nor push. They get no call. Made from an armed worktree, they inherit a path that stays.

## State and ownership

- The common Git directory owns the hook folders. Each worktree's `config.worktree` names one.

## Call paths

- E1. `commit-msg --install-managed CHECKOUT` calls `managed_hooks::install`. `install` and `managed_pre_commit` compare against the common directory's hook root and no longer against `--git-dir`.
- E2. `worktree::create` and `step_runner_shell::worktree` call `writer_hooks::arm(path, &writer_hooks::host_registry(), cargo)` after `git worktree add`, outside the mutation lock.

## Reuse

- `writer_hooks::{arm, host_registry}`, `writer_publish::{verify_managed_hooks, publication_git}`, `record_io::atomic_write_private`, the fixtures of `git_install.rs` and `writer_hooks_tests.rs`.

## Tests

With real Git. All fail today.

- X1. E1, changed. cargo target pg-hook::git_install::a_worktree_added_from_an_armed_one_keeps_its_hooks_after_the_first_is_removed. Asserts B1's refused push from B and B's running commit hook.
- X2. E1, changed. cargo target pg-hook::git_install::two_installs_at_the_same_time_both_succeed. Asserts B2's two successes, also with `config.lock` held for a second.
- X3. E1, changed. cargo target pg-hook::git_install::the_shared_setting_is_written_only_when_it_is_not_true. Asserts B3's rule: with the setting already true, an install succeeds while `.git/config.lock` stays held.
- X4. E2, changed. cargo target pg-worker-core::writer_hooks::tests::a_created_attempt_worktree_runs_the_managed_hooks. Asserts B4's armed worktree and the removal when arming fails.
- X5. E2, changed. cargo target pg-spawnd::step_runner_shell::tests::the_step_worktree_is_armed. Asserts B4's armed step worktree.

## Non-goals

- Cleaning old hook folders.
- `tools/hooks/pre-push` (Python, frozen) and its temporary checkout.
- The unmanaged install's relative path `tools/hooks`.

## Acceptance

Commands: `cargo test --locked --manifest-path rust/Cargo.toml -p pg-hook --test git_install`, `cargo test --locked --manifest-path rust/Cargo.toml -p pg-worker-core --lib -- writer_hooks worktree` and `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --lib -- step_runner_shell`.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A push from the second worktree is checked after the first is removed. | X1 |
| B2 | E1 | Two installs at the same time succeed. | X2 |
| B3 | E1 | The shared setting is written only when needed. | X3 |
| B4 | E2 | Every path that hands a worktree to a writer arms it. | X4 X5 |
