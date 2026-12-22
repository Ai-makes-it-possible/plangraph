Add persistent repository runner registration with listener repair and cleanup, plus canary-backed Linux pool placement and hosted fallback for the merge-queue Rust replay job.

- Run only the native changelog/docs check and the spec skill-link check in the changelog job for docs-only pull requests and merge groups, including changelog-only heads. Run those checks in writer fast checks.
- CI reuses the comparison base's policy binary: a push to `main` publishes it, `select` hands it to `ci-gate` under a digest, and `select` compiles dependencies once for base and head. A pull request that changes only spec, changelog and decisions-index text runs the short route (D-7478).
- A push to `main` of a commit that already passed its merge-group run starts no suites; `ci-gate` names that run and the main state reads the skipped jobs as green (D-7478).
