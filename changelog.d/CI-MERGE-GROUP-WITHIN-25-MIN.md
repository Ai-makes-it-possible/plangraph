Add persistent repository runner registration with listener repair and cleanup, plus canary-backed Linux pool placement and hosted fallback for the merge-queue Rust replay job.

- Run only the native changelog/docs check and the spec skill-link check in the changelog job for docs-only pull requests and merge groups, including changelog-only heads. Run those checks in writer fast checks.
