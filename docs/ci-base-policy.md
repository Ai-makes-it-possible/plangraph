# CI base policy binary

The `select` and `ci-gate` jobs of the `tests` workflow judge a candidate with the `plangraph`
binary of its comparison base. Both reuse a prebuilt copy of that binary and compile it only when
there is none they can trust (D-7478).

## Sources, in order

1. **Hand-over inside one run** (`ci-gate` only). `select` uploads its base binary, in `plangraph.tar`, as the artifact
   `ci-policy-run` and publishes its SHA-256 as the job output `base-policy-sha256`. `ci-gate`
   compares the download with that output; a digest file beside the artifact has no authority.
   This also serves a queue entry whose base is the previous entry, which no push has published.
2. **Published by a push to main.** The job `Publish the CI policy binary` builds the pushed commit
   from an exported copy and uploads `plangraph.tar` (the binary; tar keeps the execute bit an artifact drops) with
   `plangraph.tar.sha256` as `ci-policy-main`
   (kept 14 days). A run qualifies only when its repository and head repository are this one, its
   workflow path is `.github/workflows/tests.yml`, its event is `push`, its branch is `main`, its
   head is the base SHA and the publisher job succeeded. The rest of the run may still be going.
3. **Build.** Any refusal, a missing artifact or a wrong or missing digest prints a warning and
   compiles the base as before. The policy is never skipped.

Artifacts are used, not the Actions cache: a pull request can write a cache entry under any key.

## Where the fetcher comes from

The fetch and the checks are `rust/worker-core/src/ci_base_policy.rs`. The workflow reads that one
file from the **base commit** (`git show`), compiles it alone with the runner image's `rustc` in an
empty directory, and runs it before any Cargo build. It uses only the standard library, `gh`,
`sha256sum`, `tar` and `timeout`. A candidate's copy of the file never runs; a change to it takes effect
after it has merged. A base without the file compiles as before, so the first pull request with
this route, and every run against an older base, gain nothing.

## One dependency build in select

When `select` compiles the base, it builds into the checkout's `rust/target`, copies the binary out,
records its digest and uploads it before any head code runs. The head build then reuses the
compiled dependencies. Cargo judges workspace crates by mtime, and the head checkout is older than
the base outputs, so the step touches every tracked file first.

## Limits

Push runs on `main` share one concurrency group: a push run waits for the previous one, and a
waiting run is replaced by a newer push. A base without a finished publisher job is a miss and is
compiled. The publisher is an optional job of the red-main matrix; `ci-gate` waits for it but its
result is no coverage requirement.
