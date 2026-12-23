# PR CI always runs repository guards

Plan source is `plangraph:PR-CI-ALWAYS-RUNS-REPOSITORY-GUARDS` at base `52da81297`.

Extend `.github/workflows/tests.yml::changelog-docs` to run the Rust guard command on regular PR runs that evaluate suites, including empty affected Rust selections and full-result reuse. Keep the draft lane admission witness and the changelog check for other events.
D-7453 (A) defines the docs-only exception for both pull requests and merge groups. For a classified head, the changelog job runs only `pg-policy --check-changelog-docs` and the spec skill-link check, including changelog-only heads. Writers run the same two checks locally. Restore the existing PR Rust dependency cache on the regular PR route and allow a cold build to finish.
The `ci-gate` job requires a successful PR guard job even when the comparison-base policy can reuse a full result.

`rust/plangraph-cli/src/ci_select/repository_guards.rs` owns the regular PR invocations for `plangraph ci repository-guards`. Run the selector input tests, worker executable fixtures, changelog/docs-map policy, and Rust `docs/SPAWNER.md` cap and prompt-rules test. Preserve the cap, headroom, link, and prompt assertions of the replaced Python test.

Acceptance requires Rust tests pinning the regular guard list, the two-check docs-only route for both events, workflow gating independent of affected Rust selection, and a per-head Gate-Edit grant.
