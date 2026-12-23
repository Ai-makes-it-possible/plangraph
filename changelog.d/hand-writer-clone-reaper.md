The worktree sweep timer reports eligible hand-writer clones and Cargo caches after their pull request closes or merges. A host can opt into deletion after reviewing its first report.

Hand-writer cleanup runs before the worktree report and rechecks pull and
publication evidence at unlink. A busy cleanup lock defers the scheduled pass.

The scheduled sweep reports unavailable evidence as a unit failure and preserves nested protected projects. Host-sync can reclaim eligible caches from finished hand-writer clones after the same host opt-in.

Clone-local skips leave the scheduled pass running, including local-path
origins and unborn branches on older Git. Publication checks retain unpublished
history held by any local ref or reflog.

Hand-writer cleanup reports unreadable checkouts without stopping the sweep,
verifies published default branches and nested checkouts, and writes a bounded
journal summary alongside the complete private report.
