- The daily worktree sweeper retires old merged local branch names after saving a synced restore list and alerts when at least 4,500 names remain.

The daily merged-folder sweep also counts a folder as merged when its pull request was squash-merged at exactly its head (a later commit keeps it), and the sweep unit runs it with --apply and a restore list.
