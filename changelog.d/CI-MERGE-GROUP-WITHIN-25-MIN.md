Add persistent repository runner registration with listener repair and cleanup, plus canary-backed Linux pool placement and hosted fallback for the merge-queue Rust replay job.

- Run only the native changelog/docs check and the spec skill-link check in the changelog job for docs-only pull requests and merge groups, including changelog-only heads. Run those checks in writer fast checks.
- CI: scrub, file size, new code, changelog/docs and Rust lint are one job `new-code-lang` with one checkout; every check runs and is named when it fails. Test jobs take the helper, the PostgreSQL fixtures and the Rust test archive checked against the SHA-256 job output, the Python shards build no `pg-policy` of their own, and `ci-gate` builds nothing from the head.
