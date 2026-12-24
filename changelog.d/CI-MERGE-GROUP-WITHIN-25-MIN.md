Add persistent repository runner registration with listener repair and cleanup, plus canary-backed Linux pool placement and hosted fallback for the merge-queue Rust replay job.

- Run only the native changelog/docs check and the spec skill-link check in the changelog job for docs-only pull requests and merge groups, including changelog-only heads. Run those checks in writer fast checks.
- CI reuses the comparison base's policy binary: a push to `main` publishes it, `select` hands it to `ci-gate` under a digest, and `select` compiles dependencies once for base and head. A pull request that changes only spec, changelog and decisions-index text runs the short route (D-7478).
- A push to `main` of a commit that already passed its merge-group run starts no suites when `main` holds the current Rust caches; `ci-gate` names that run and the main state reads the skipped jobs as green (D-7478).
- A pull request that changes the planner page runs the browser job, one that changes an input of the examples generator runs the PostgreSQL suite, which checks the committed examples, and the run summary names the jobs left to the merge queue (D-7478).
- A push to `main` builds the Rust caches it saves from nothing instead of on an older cache. The kept old artifacts had doubled the cache to 9.6 GB, which filled the disk of a merge run and evicted the other caches.
