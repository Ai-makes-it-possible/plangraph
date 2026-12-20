The worktree sweep timer reaps published, clean hand-writer clones after their pull request closes or merges. It reports each retained path and can reclaim ignored Cargo targets separately.

The scheduled sweep reports unavailable evidence as a unit failure, preserves nested protected projects, and skips PR lookups for cache-free checkouts during pressure cleanup.
