# HYGIENE-ENDED-SESSION-FOLDERS

- plan_source. `plangraph:HYGIENE-ENDED-SESSION-FOLDERS`, measured on 2026-12-23. SHA-256 6ae2fb62d5b93570da33445fcf41af3d3fe4c70403884d6bc7263a568d1eeeeb (item block of the spec brief).
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. e852e3732b6fbaf43bb34b87fafd256a37fd95dc80f16c6cbb1ed68a633a0005
- tree SHA-256. 972c9fff35a4c570947ebff47224c87a46ded1fddd391a11e026be19fce7e6bd
- evidence_after_deploy. A dry run list from the Keeper computer accepted by pipeline-plan, then one pass with the switch on, with the size of the session folders before and after.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Each pass of `pg-disk-hygiene` on Linux looks at every session folder under the job roots and removes its `tmp/` folder when nothing needs it. The rest of the session folder stays. It runs with or without disk pressure. It removes nothing until the switch is set.

`tmp/` is removed only when all of this holds. The first failed rule is the reason in the list.

| Reason | Rule that failed |
| --- | --- |
| `state_unreadable` | `state.json` is missing or cannot be parsed. |
| `session_not_ended` | Its `state` is not `done`, `stopped` or `failed`. |
| `kept_project` | The session or a repository in `tmp/` belongs to a kept project. |
| `recent_change` | A file in `tmp/` changed within 48 hours. |
| `process_inside` | A process has its working directory or an open file in `tmp/`, or the process list is unknown. |
| `link_outside` | `tmp/` is a link, or holds a link that leads out of the session folder. |
| `git_not_saved` | A Git checkout in it has uncommitted files, a stash, or a commit on no remote, or Git cannot say. |
| `named_in_handoff` | A handoff or card names a path inside `tmp/`. |
| `handoffs_unknown` | No handoff folder is set, or one cannot be read. |
| `changed` | The session folder or `tmp/` is not the one that was judged. |

## Decision sources

- Decided: job roots are `PG_HYGIENE_JOB_ROOTS` (colon list), default `$HOME/.claude/jobs`.
- Decided: the switch is `PG_HYGIENE_SESSION_TMP=apply` together with `--apply`. Any other value only lists. The unit already passes `--apply`, so the separate switch is what waits for the word of pipeline-plan.
- Decided: kept projects are names in `PG_HYGIENE_KEEP_PROJECTS` (comma list): a path component, or the repository name of an `origin`, of the session's `cwd` or of a checkout in `tmp/`. An unset variable means the switch has no effect. The private project the item names goes into the env file of the computer, never into the repository.
- Decided: handoff and card folders are `PG_HYGIENE_HANDOFF_DIRS` (colon list). A regular file there that contains `jobs/<id>/tmp` keeps the folder.
- Decided: a linked worktree leaves through `git worktree remove` without `--force`; a refusal keeps the whole `tmp/` as `git_not_saved`. All checks run again right before the removal.
- Decided: a job folder has no owner lock, so identity and a rename protect it. Discovery records `disk_hygiene::file_identity` of the session folder and of `tmp/`. After the second checks, `tmp/` is renamed to `tmp.reap` beside it, `state.json` and the processes are checked once more and both identities compared. It is removed only when all hold, else renamed back with `changed`.
- Decided: neither rename replaces a folder (`libc::renameat2` with `RENAME_NOREPLACE`). When a new `tmp/` exists at the restore, both stay and `tmp.reap` is listed `changed`. Discovery judges a `tmp.reap` it finds by the same rules as `tmp/`, so the next pass takes up what a killed one left.

## State and ownership

- The new module `disk_session_tmp.rs` owns the rules. No state of its own.
- The hygiene report gets the list `session_tmp`: path, bytes, age in hours, `remove` or `keep`, reason. It is printed in a dry run and in a real one.

## Call paths

- E1. `pg-disk-hygiene` → `linux_pass::execute_with` → `disk_hygiene::sweep_session_tmp`, after the finished-runs sweep, under the same deadline and report.

## Reuse

- `idle_tree` and `scan` for age and size, the process inventory closure of the pass, `disk_hygiene::git`, the `before_unlink` budget.
- The reading of `state.json` follows `pg-session-resume` (`JobState`); only the field `state` is needed, so no crate dependency is added.

## Non-goals

- Removing anything of a session outside `tmp/`, ending a session, changing the disk limits.
- Windows and Python session reaping.

## Tests

In `rust/worker-core/tests/disk_session_tmp.rs`, each case in a folder of its own with real Git. All fail today.

- X1. E1, changed. cargo target pg-worker-core::disk_session_tmp::an_ended_old_folder_loses_tmp_and_keeps_its_record. Asserts B1's removal at 49 hours, a clean pushed worktree removed included.
- X2. E1, changed. cargo target pg-worker-core::disk_session_tmp::each_unfit_folder_is_kept_with_its_reason. Asserts B2's reason for each row of the table, a change 1 hour ago and a dirty and an unpushed worktree included, a `tmp/` swapped after discovery (`changed`), a pass killed after the rename (the next one removes `tmp.reap`) and a `tmp/` made again before the restore (both stay).
- X3. E1, changed. cargo target pg-worker-core::disk_session_tmp::a_dry_run_deletes_nothing_and_lists_each_folder. Asserts B3's list, for `--dry-run` and for an unset switch.

## Acceptance

Command: `cargo test --locked --manifest-path rust/Cargo.toml -p pg-worker-core --test disk_session_tmp --test disk_hygiene`.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | An ended folder older than 48 hours loses `tmp/`; its record stays. | X1 |
| B2 | E1 | Every other folder is kept with a named reason. | X2 |
| B3 | E1 | A dry run deletes nothing and prints path, size, age and reason. | X3 |
| B4 | E1 | The live list is accepted and one real pass frees space. | judged: needs the live computer and the word of pipeline-plan / accepted list, then a smaller size after one pass / the `session_tmp` list of the report and `du -sh` of the job root before and after |
