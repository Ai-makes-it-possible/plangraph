# PR CI always runs repository guards

Plan source is `plangraph:PR-CI-ALWAYS-RUNS-REPOSITORY-GUARDS` at base `52da81297`.

Extend `.github/workflows/tests.yml::changelog-docs` to run the Rust guard command on every PR run that evaluates suites, including docs-only diffs, empty affected Rust selections, and full-result reuse. Keep the draft lane admission witness and the existing changelog check for other events.
Restore the existing PR Rust dependency cache for this job and allow a cold build to finish.
The `ci-gate` job requires a successful PR guard job even when the comparison-base policy can reuse a full result.

`ci_select/gate.rs` owns the four invocations for `plangraph ci repository-guards`. Run the selector input tests, worker executable fixtures, changelog/docs-map policy, and Rust `docs/SPAWNER.md` cap and prompt-rules test. Preserve the cap, headroom, link, and prompt assertions of the replaced Python test.

Acceptance requires a Rust test pinning all four invocations, a workflow rule proving that guard execution and gating are independent of affected Rust selection, and a per-head Gate-Edit grant.
