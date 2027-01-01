# CI base policy binary

The `select` and `ci-gate` jobs of the `tests` workflow judge a candidate with the `plangraph`
binary of its comparison base. Both reuse a prebuilt copy of that binary and compile it only when
there is none they can trust (D-7478).

## Sources, in order

1. **Hand-over inside one run** (`ci-gate` only). `select` uploads its base binary, in `plangraph.tar`, as the artifact
   `ci-policy-run` and publishes its SHA-256 as the job output `base-policy-sha256`. `ci-gate`
   compares the download with that output; a digest file beside the artifact has no authority.
2. **Published by a push to main.** The job `Publish the CI policy binary` builds the pushed commit
   from an exported copy and uploads `plangraph.tar` (the binary; tar keeps the execute bit an artifact drops) with
   `plangraph.tar.sha256` as `ci-policy-main`
   (kept 14 days). A run qualifies only when its repository and head repository are this one, its
   workflow path is `.github/workflows/tests.yml`, its event is `push`, its branch is `main`, its
   head is the commit being checked and the publisher job succeeded. The rest of the run may still be going.
   The publisher is scheduled only for a push to `main`, never for a pull request or a merge group.
   `ci-gate` does not depend on it. When it fails it prints a notice and the run stays green.
   It starts after `select`.
3. **A merge queue hand-over** (merge runs only, when no push has published for that commit). See
   [the program of the entry ahead](#the-program-of-the-entry-ahead).
4. **An unchanged first-parent ancestor.** Starting at the base, the fetcher walks up to ten
   first-parent steps. It checks every step for build input changes using the same path rules as
   for queue hand-overs and stops at the first such change. At each eligible commit, it looks for
   a publication first, then a hand-over if this is a merge run. An unfinished publisher or
   unreadable hand-over report leaves the search free to look farther back.
5. **Build.** If the search finds no usable program, reaches its deadline, or cannot validate a
   selected artifact, it prints a warning and compiles the base.

Artifacts are used, not the Actions cache: a pull request can write a cache entry under any key.

## The program of the entry ahead

A stacked merge run can use a program that an earlier merge run handed to its own `ci-gate`
(`ci-policy-run`). That run fetched or compiled the program for its own base. The search visits
commits nearest first and uses the same checks for an ancestor as for the current base.

The fetcher takes it only when all of this holds:

- The commit being checked has two parents. Its first parent is the base of the producing merge run.
- The entry ahead changed no path the program is built from. That is `SOURCES` in the fetcher (the
  selector, the runner placement with its GitHub adapter, the fetcher and the `tests` workflow) and, by
  file name, any `Cargo.toml`, `Cargo.lock` or toolchain pin and anything under `.cargo`. The planner files that count the affected Rust tests (`fast_check_selector.rs`, `fast_check_affected.rs`) are among the sources, because the selector counts a pull request's plan with them.
- The run is a `merge_group` run of the `tests` workflow of this repository. Its head is the commit
  being checked, and its queue ref names that commit's first parent. The fetcher checks this extra
  edge for a hand-over at the tenth ancestor because the artifact was built for that parent.
- In that run the select job finished its build step, its hand-over step and the step after it with
  success. The select job is still running or has succeeded. The last step carries in its name the artifact id and the SHA-256 that the upload step
  itself put out: `Handed over artifact <id> sha256 <digest>`.
- The reported artifact is a `ci-policy-run` of that run, repository and commit and has not expired.
  Only that artifact is taken. A later upload under the same name has another id and is never asked
  for.
- The SHA-256 of the downloaded zip is the reported one.

The fetcher queries runs for the exact base. For ancestors it shares one recent page of up to 100
main push runs and, when eligible, one page of up to 100 merge runs. It matches each run to an exact
commit SHA before looking up jobs or artifacts. A pull request checks only push publications at
the base and its ancestors. The entire fetch shares 60 seconds, including Git reads, run and job
lookups, download, digest verification, and extraction. Each command gets the remaining time and
is killed with its children when that time runs out.

The hand-over step of the entry ahead is best effort: it has one minute, and its failure does not fail
the select job. It only reports what the upload step put out, so every check above still applies. When
it leaves no readable report, the entry behind can use an older eligible program.

The log of the step "Build the base CI policy" shows which way a run went:

```
Base CI policy binary: published by push run <run> at commit <commit>, <steps> steps back
Base CI policy binary: handed on by merge run <run> at commit <commit>, <steps> steps back
::warning title=Base CI policy binary::<reason>; compiling the base policy
```

The run that takes a program hands it to its own `ci-gate` and to the entry behind it, as if it had
built it.

## Where the fetcher comes from

The fetch and the checks are `rust/worker-core/src/ci_base_policy.rs`. The workflow reads that one
file from the **base commit** (`git show`), compiles it alone with the runner image's `rustc` in an
empty directory, and runs it before any Cargo build. It uses only the standard library, `git`, `gh`,
`sha256sum`, `unzip`, `tar` and `timeout`. A candidate's copy of the file never runs; a change to it takes effect
after it has merged. A base without the file compiles as before, so the first pull request with
this route, and every run against an older base, gain nothing.

## Before any candidate step

In `select` and in `ci-gate` no step of the candidate checkout (an action under `./.github/actions`)
runs before the base binary is in place. The step reads the base commit's Git objects into fresh
folders under the runner's temporary folder, and rustup installs the toolchain that the base
export's `rust-toolchain.toml` names. `select` records the digest and uploads the archive in the
same stretch; the candidate's toolchain setup follows. All steps of a job share one runner user,
so later steps can still write that folder. What they cannot change is the digest output, and
`ci-gate` gives its verdict before its own candidate setup. They can replace the uploaded artifact:
the digest output catches that inside the run, and the reported id and digest for the entry behind.

## Who selects the suites

The base program selects, so a run does not compile the pull request's program for it
(`plangraph ci select-by-base`). It reads the diff and the Cargo manifests from the pull request's
tree, so a new test target or crate is selected; its suite tables are its own. When the change
touches a path the selector is built from, the pull request's program is compiled and selects too,
and the job takes the union: a suite either names runs, and a run stays affected, limited to
packages or skipped for an earlier result only when both say so. The tree guard mode is the base
program's, the one its `ci-gate` expects, as long as the base program selects. When it cannot
select, every suite runs and the mode is the pull request program's. The list of paths is `SOURCES` in
`rust/worker-core/src/ci_base_policy.rs`; the base program prints it. `Cargo.lock` and the
toolchain pin are not on it: the selector matches their names and never reads them. Without a base
program that has this command, the pull request's program selects alone.
It includes the path and lock file modules, because the runner placement finds its state folder and guards its refresh through them.

A merge group passes no `--full`: it takes the same route as a pull request, with the queue entry's own
base and head. A merge group with a changed selector therefore runs every suite either program names.
When the base program already selects every suite in full, the queue takes that answer and builds
nothing: the pull request's program could add no suite. It is still built when the pull request's
workflow reads an output the base program does not know, such as a new suite, and in the pull request's own run.

## One dependency build in select

When `select` compiles the base, it builds into `ci-shared-target` in the runner's temporary folder,
copies the binary out, records its digest and uploads it. A head build for the selection uses the same folder and so
reuses the compiled dependencies. Cargo judges workspace crates by mtime, and the head checkout is
older than the base outputs, so the step touches every tracked file first.

## A push that skips the suites

A push to `main` of a commit whose merge-group run passed starts no suites when `main` also holds the
current Rust caches (see Limits). `ci-gate` prints a line
naming that run after its verdict. The line comes from the workflow itself, so it appears from the
first such push, whatever the base binary can do.

## Size of the build caches

A pull request or merge run whose lock file changed restores the newest older cache and rebuilds only what
differs. On a push to `main` a job that saves a cache restores one only under its exact key, the job
`helper` included, which saves the release build the Python shards take: a cache
built on an older one would keep both sets of artifacts, grow with a changed lock file and push the
other caches out of the repository's 10 GB.

The job `rust` removes the build products of the workspace's own crates before it saves `rust-deps`
(input `clean-workspace` of `cache-save`). A new checkout gives every source file a new time, so Cargo
rebuilds these crates in any case, and unpacking them cost each job minutes.

Every job that restores `rust-deps` sets `CARGO_PROFILE_DEV_DEBUG=0` and
`CARGO_PROFILE_DEV_STRIP=debuginfo`. The stripped test binaries make the nextest archive smaller for
the jobs that download it; a backtrace in CI names functions but no source lines. A job without both
settings would compile every cached dependency again, so a change of them needs a new cache key.

## Limits

Push runs on `main` share one concurrency group: a push run waits for the previous one, and a
waiting run is replaced by a newer push. An unchanged ancestor can supply the program while the
base publisher waits for a runner. The publisher is an optional job of the red-main matrix.

Only push runs on `main` save the build caches that other runs can read; a merge group's caches are
visible to no other ref. A passed push therefore skips only when `main` lists a cache under each
current key of `rust-deps`, `rust-worker-dev`, `rust`, `rust-lint` and `rust-cross`, as the selection
step computes them. With one missing, or a list the run cannot read, the suites run and the step's
log names the missing keys. A landing receipt skips under the same condition; a text-only merge
skips without it, because it changes no input of a cache. A push saves only the caches of the suites it selects, so a key stays
missing until a push selects its suite. Self-hosted Linux runners save no `rust-deps`,
`rust-worker-dev`, `rust-lint` or `rust-cross` cache, so their pushes keep running suites. The
check does not cover the `rust-worker-guard`, pip or browser caches; it does count the two apt package-cache keys.

The protobuf compiler with its includes and bubblewrap come from the Actions cache on GitHub-hosted runners
only; self-hosted and pool runs neither restore nor save it. A push on `main` saves the verified package files
once for each runner image and each state of the checksum list, which sits inside the install command of
`tests.yml` (a gate path); the cache keys end in the digest of that list and a test recomputes it. Every other run
only restores, under the install step's own condition. Before the install, a cached entry that is not a regular
file with a listed sha256 is removed and named on a `CI-APT-REJECTED` line, without a hash. The install then runs
first with the index the image has; only after that failed do three tries refresh the package index, every call
bounded, the step within its 475 seconds. A file the install downloaded is copied back only when listed. One that
is not listed yet is named on a `CI-APT-NEW-SUM <hash>  <name>` line, printed after apt checked it against the
signed index: add that line to the list and the new digest to both cache keys. Such a run saves nothing, and an
exact cache hit can still download a newer version the image index names, so a hit proves only that the files
listed were at hand. Measure the step in the run's timing: the failed run that led to this spent its three
60-second index updates before the install.
