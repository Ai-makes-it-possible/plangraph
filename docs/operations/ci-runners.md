# Self-hosted CI runners: Linux host setup

`plangraph runner` sets up the Linux side of a dedicated CI host (a WSL or plain Linux distro, run as root inside it). Host-to-label and account mappings live in configuration.

## Commands

- `plangraph runner plan --os linux --count N [--config FILE]` observes the host and prints the ordered action list. An empty list prints `nothing to do`. It changes nothing.
- `plangraph runner install --os linux --count N [--config FILE]` applies the same list as root. A second run on a finished host applies nothing.
- `plangraph runner check [--count N] [--config FILE]` (as root) runs the self-checks per runner user and exits 1 when any check fails. A missing temporal-cli binary is a warning only: setup-temporal downloads it during the first workflow run.

The config defaults to `~/.config/plangraph/ci-runners.toml`; see `docs/operations/ci-runners.example.toml` for every key (placeholder values only).

## What install does

1. apt packages from `apt_packages` (default protobuf-compiler, libprotobuf-dev, git, curl, build-essential), waiting on the dpkg lock.
2. Users `<user_prefix>1..N` with lingering, and `/etc/sudoers.d/ci-apt` granting each runner user exactly one root command with fixed arguments, `/usr/bin/apt-get -o DPkg::Lock::Timeout=600 install -y protobuf-compiler libprotobuf-dev` (no wildcard, no other apt invocation; the workflow's protoc fallback), written with the escapes sudoers needs for `:` and `=` and checked with `visudo -cf` before it is installed.
3. The Actions runner tarball (`[actions_runner]` url + sha256) downloaded once into `/var/cache/plangraph-runner`, verified and unpacked into each `~/runner` for single-use JIT runners. Repository registration is a separate operation.
4. The Python tool-cache seed (`[python_seed]` url + size + sha256) verified before `setup.sh` runs, `requirements_file` preinstalled, then the tree is root-owned and read-only. It is re-seeded when the pinned sha or the requirements file changes.
5. Per user: a writable `~/hostedtoolcache` with a `Python` symlink to the seed, Playwright chromium (needs playwright in the requirements file), the `~/.cache/temporal-cli` symlink to the runner cache, and `~/run-one.sh`.
6. Once: `playwright install-deps chromium`.

`run-one.sh` exports the tool-cache variables, installs rustup when missing, reads and deletes `~/jit`, runs one job with `run.sh --jitconfig`, and cleans `_work`. The single-job JIT token is passed as `run.sh --jitconfig` (GitHub's only interface), so it is visible in the runner process arguments until the job ends. Install therefore mounts `/proc` with `hidepid=2` (remount plus an `/etc/fstab` line), which hides other users' processes from the runner users, and `runner check` fails when it is not active. `temporal_test_address` must be `host:port`, apt package names must match `[a-z0-9][a-z0-9+.-]*`, and version segments may not be dot-only. It never sets `CARGO_TARGET_DIR`: the workflow owns it.

Plan and install print download URLs as host and path only. A tool-cache or temporal link that exists with another target stops the plan, and a version upgrade clears `~/runner` before unpacking.

A checksum or size mismatch refuses: a download is kept only when it matches the pin, and a cached file with another sha256 stops the plan.

## Persistent repository registration

D-7396 uses one dedicated, prepared Linux account per enrollment. Set `[repository_runner]` in the host's `ci-runners.toml` with the repository slug, the account's one-based `user_index`, and the approved label for that host (`plangraph-linux-dell`, `plangraph-linux-ws` or `plangraph-linux-tower`; the second and third runner of the `ws` host take `plangraph-linux-ws-2` and `plangraph-linux-ws-3`, each with its own account and its own configuration file; one canary slot per label, and at most three runners in the pool over all hosts). Keep the same mapping in `CI_QUEUE_CANARY_LABELS` and the deployment record. Reserve that account for the persistent listener. The test `pool_runners_are_unreachable_from_outside_pull_requests` (`rust/plangraph-cli/tests/ci_workflow_rules/runner_reach.rs`, run with the rules of `runner_routing.rs`) is the proof that the committed workflows route no outside pull request to a pool runner. It allows a self-hosted runner only in workflows triggered by `merge_group`, `pull_request`, `push`, `schedule` or `workflow_dispatch`, and cannot cover a pull request that edits a workflow: that relies on the fork-run approval setting named in `docs/ci-gate.md`. Under every trigger it also refuses a job whose `uses:` is not a plain `./` path to a workflow of this repository (the called workflow picks the runner, unread) and a job with neither `runs-on` nor `uses`.

Run `runner plan`, `runner install`, then `runner check` before registering. `--count` prepares the accounts 1 to that number and must be at least the `user_index` you register: for the second or third runner of a host use `--count 2` or `--count 3`, then run `runner register` once per account with its own configuration file and a new token. Use the fleet account's authenticated GitHub CLI to obtain a repository registration token.

```bash
set -euo pipefail
REPO=$(gh repo view --json nameWithOwner --jq .nameWithOwner)
plangraph runner plan --os linux --count 1 --config ci-runners.toml
sudo plangraph runner install --os linux --count 1 --config ci-runners.toml
sudo plangraph runner check --count 1 --config ci-runners.toml
runner_token=$(mktemp)
trap 'rm -f -- "$runner_token"' EXIT
chmod 0600 "$runner_token"
gh api --method POST "repos/$REPO/actions/runners/registration-token" --jq .token > "$runner_token"
sudo plangraph runner register --token-file "$runner_token" --config ci-runners.toml
```

The registration command consumes the token file before reading the host configuration. It verifies the cached tarball and installs an enabled systemd service in the host system manager. GitHub's listener runs as the dedicated account under `~/repository-runner`, with its own `_work` and the prepared tool cache. The host must have `hidepid=2`. The token is passed only to GitHub's configuration process, with its output suppressed. The runner registers with its per-runner label alone, allowing the hosted canary to target it without making it eligible for generic legacy labels. A repeated registration can restore missing launchers from the pinned tarball while retaining the existing registration and work directory. Use `systemctl status plangraph-runner-LABEL.service` and the authenticated runner inventory to diagnose startup.

Use the enrollment's original label and a repository removal token to stop the service and remove its registration. Before removing an admitted runner, turn off `CI_SELF_HOSTED` or drop its canary run ID and refresh the shared pool. If local registration or service settings have drifted, the command stops and removes the named service. When it cannot verify or remove the GitHub enrollment, it exits with an error after local cleanup. Verify the remaining runner in the authenticated inventory and remove it by ID. Preserve the stale registration file as evidence until that reconciliation is complete.

```bash
REPO=$(gh repo view --json nameWithOwner --jq .nameWithOwner)
runner_token=$(mktemp)
trap 'rm -f -- "$runner_token"' EXIT
chmod 0600 "$runner_token"
gh api --method POST "repos/$REPO/actions/runners/remove-token" --jq .token > "$runner_token"
sudo plangraph runner unregister --token-file "$runner_token" --config ci-runners.toml
```

## Disposable container runner

Run `plangraph runner container serve --config FILE` on Linux as the account with
Docker access and an authenticated `gh` login with repository administration write
access. Use one service instance for the repository and keep it private and
closed to forks while the service runs. The
[example config](container-runner.example.toml) lists every required key. Set a
dedicated workflow label, distinct local image tags, a positive Docker memory limit,
a process limit, CPU quota and the DNS names the jobs need. A leading dot allows
the named domain and its subdomains. Prefer individual names, including those for
artifact storage, and use suffixes only where the names vary.

- Before each registration, GitHub must report private visibility, disabled
  forking and zero existing forks. A missing, unreadable or ineligible answer
  exits nonzero. The GitHub JIT endpoint creates one registration with the one
  configured label.
- The service builds both digest-pinned images from the Dockerfiles in `setup/`.
  The runner joins an internal IPv4 bridge in isolated gateway mode. Squid
  alone also joins an outer bridge. It accepts only CONNECT to port 443 for
  the configured names and checks their resolved addresses for private,
  loopback, link-local and carrier-grade NAT ranges.
- Docker runs each job as the unprivileged `runner` user with all capabilities
  dropped, no privilege escalation, memory and swap capped together, a
  process limit, a CPU quota and low CPU shares. The job has a fresh filesystem
  with no host directory, volume or Docker socket attached. Docker injects
  the proxy address and the JIT value. The Docker client receives the JIT value
  through its environment and its arguments contain only the variable name.
  Service and Docker logs omit the value.
- When the container exits, Docker removes it. The service reconciles the JIT
  registration before requesting the next one. Failures back off from one
  second to one minute. SIGTERM stops and removes the container, deletes its
  registration if it still exists, and removes the proxy and both bridges.
  Cleanup failures are reported with the runner identifier.

A job step can read its GitHub job token and the one-job registration material
inside its own container. The registration cannot receive a second job.
The proxy controls destinations. Data the job sends to an allowed endpoint can
leave the container.

The account needs a Docker Engine that supports isolated bridge gateway mode and
enforces the requested cgroup limits. The service requires no sudo or host firewall
step. The optional user unit template
`deploy/systemd/plangraph-container-runner@.service` adds low CPU scheduling
priority and reads `~/.config/plangraph/container-runner-INSTANCE.toml`. Existing
profiles leave the template uninstalled.

## Merge-queue canary and pool

On protected `main`, dispatch `ci-queue-support.yml` with `operation=canary` and one slot from the JSON object in `CI_QUEUE_CANARY_LABELS`. The hosted resolver runs `plangraph runner canary-label SLOT` and supplies one scalar label to a job that checks the Linux listener, its user ID and what the Rust archive needs (see below); a runner that lacks any of it fails the canary and gets no pool label. The canary job's name states the version of its checks, and the refresh accepts only the present one: a run ID recorded under an older version fails the refresh, so dispatch a new canary for each slot and replace every ID. Record its green workflow run ID in the JSON array `CI_QUEUE_CANARY_RUNS`. Begin with one enrollment and add the second only after a green merge-group run whose `rust-spike` job ran on the first. The pool record states the version of the canary checks its runners have passed. A record without that version, or with another one, places no job: after the checks change, merge runs stay on GitHub's runners until a runner has passed the new canary, its run ID is recorded and the pool is refreshed. Slots without a new canary stay out of the pool.

`plangraph land-queue tick` on the trusted landing host renews `CI_QUEUE_LINUX_POOL` in act mode when less than half of its 15-minute validity remains or the offer is missing. Set `GITHUB_REPOSITORY_ID`, `CI_QUEUE_POOL_LABEL`, `CI_QUEUE_CANARY_LABELS`, `CI_QUEUE_CANARY_RUNS` and `CI_SELF_HOSTED` in the [landing tick's environment file](../land-queue.md#land-queue-tick). Give the tick's repository credential Actions read, Administration write and Variables write permissions for the refresh.

When switching from the hosted publisher, clear the repository's `CI_QUEUE_POOL_LABEL` and let queued or running hosted refresh jobs finish before enabling refresh in the tick. Once the new tick is installed and configured, use `systemctl stop TIMER.timer` to stop the transient `runner refresh-pool` timer. Use the stopgap's unit name and add `--user` for a user timer. Check the tick journal for the next publication. Canary dispatch still uses the repository's `CI_QUEUE_CANARY_LABELS`.

The landing host reads the site host registry (`PG_LANDING_HOSTS` can override the path). Add each approved per-runner label to the `aliases` of the registry entry for its computer. When several runner registrations share a machine, put all their labels on that same entry. The refresh uses the fleet capacity probe, including its existing SSH routes for remote hosts, and the CPU load cutoff from the host's placement profile. It excludes runners at or above the cutoff and runners with no usable reading. The refresh log lists each exclusion by runner label and ID and records the reason as `host_overloaded` or `load_unavailable`. A missing reading also fails the command, so a wrong alias or an inventory-only entry shows; the entry must be a work host. When load excludes every qualified runner, the record is empty and those runners keep the shared label for jobs that were handed out before. A publisher on a computer without a host registry, such as the hosted refresh job, does not judge load and logs `load_judged: false`.

The refresh joins each pinned successful canary attempt and job to the current runner ID and label. It accepts the system `unknown` for registrations without default labels because the canary itself checks for Linux. It reconciles `CI_QUEUE_POOL_LABEL` (a scalar beginning `plangraph-queue-`), revokes it from excluded registrations and publishes the read-back IDs, canary job IDs, online flags and 15-minute validity window to `CI_QUEUE_LINUX_POOL`. A missing or offline qualified enrollment still fails the refresh after publication. The tick logs a refresh failure after recording its landing work. If load excludes every online runner, the refreshed record sends new merge runs to GitHub's runners.

Enable `CI_SELF_HOSTED=1` after the first refresh. Clear the stale `CI_LINUX_RUNNER_LABELS` setting before enabling the pilot so legacy Linux jobs stay hosted. The comparison-base program resolves placement from the record and the exact same-repository candidate. Unverified queue membership, expired or invalid records, and an unavailable pool select `ubuntu-24.04`. GitHub's attempt jobs endpoint records which runner executed the job, when it was created and when it started and finished. Join those timestamps with the placement reason in the hosted selector log. If a runner vanishes after scheduling, its job fails; revoke its eligibility and retry through the merge queue with a new selection.

### Compile jobs per pool runner

The pool's runners share one computer, so a pool job starts `nproc / CI_POOL_RUNNERS` Cargo jobs (at least one; `CI_POOL_RUNNERS` defaults to 3, the number of queue runners, and a runner's own environment file can set it; a value that is not a positive whole number counts as 3). The runners together then start no more compile jobs than the computer has threads. Test threads stay at 8.

### Which jobs use the pool

Only merge-group runs use it, and only the job `rust-spike` is handed out. `rust` (the Rust workspace job) runs on GitHub too: it took 29 to 30 minutes on the loaded pool and 13.6 to 18.7 on GitHub, and a job waited 98 seconds at the median for a GitHub runner. `postgres-fixtures-build` and `helper` run on GitHub, because a pool run builds them with an empty target folder and four of them broke their 30 minute limit on 2026-12-31; they return to the hand-out when a warm pool build is proven faster than GitHub. `rust` stays on GitHub with the compiler cache off in the pool (measured 2027-01-01 on run 53114828214 and the pool load samples of the hosts lane: the pool runners are separate accounts that cannot share the one compiler-cache socket of a computer without a host permission change, and the pool computers stood at load 27 to 44 on 32 to 36 cores, so a pool archive has no room to beat GitHub's 16 minutes). The `rust-test` shards may not: their tests read `/proc` of other processes and start user scopes, and a pool runner mounts `/proc` with `hidepid=invisible` and its service has no user systemd bus. The fixture build restores the dependency cache of main on hosted runners only; a pool run keeps it off and starts cold.

A pool job starts no workspace test. The affected-plan steps of `rust` and `rust-spike` run for a pull request only (the selection sets `affected` or, for a widened plan, `archive-gap`), never in a merge run.

The `runs-on` expressions of the pool jobs ask for the event, so no output or variable leads a pull request, a push or a dispatch of these jobs to a `plangraph-queue-*` label.

Before any step executes a file of the checkout, the job `select` runs the comparison base's `plangraph runner select-jobs EVENT_FILE`. Between the base program's build and this hand-out, `select` uploads that program and one further step puts the uploaded artifact's id and digest in its name, for the queue entry behind; neither runs a file of the checkout. A merge-group run selects suites by its change, and the hand-out comes before that selection, so the step counts the suites of every pool job as selected (`CI_QUEUE_PYTEST`, `CI_QUEUE_PYTEST_POSTGRES`, `CI_QUEUE_RUST`, `CI_QUEUE_RUST_SPIKE`). The program hands a runner only to a job that one of these starts. A runner handed to a job that the run then skips is only a lost place: the skipped job claims no runner, and a selected job later in the order runs on GitHub's runners. It takes the online runners of the record, removes those an unfinished job of another run is assigned to, subtracts the unfinished jobs that wait for the pool label without a runner, and gives the rest one job each, in the order of `JOBS` in `runner/queue/hand_out.rs`, which lists `rust-spike` only: `postgres-fixtures-build`, `helper` and `rust` are not handed out and run on GitHub. A job without a free runner goes to GitHub at once. It prints `LABEL job job ...` or `ubuntu-24.04`. A missing, stale or malformed record, a failed read, a listing that holds fewer runs or jobs than its `total_count` states and a job of unknown shape give every job to GitHub. A comparison base without this command exits 2; then `runner select-pool` places `rust-spike` alone.

The hand-out is not a reservation. Two runs can count at the same moment; the later job waits for the runner. A run attempt above 1 uses no pool runner, so a repeat of failed jobs goes to GitHub. A runner that disappears fails its job; nothing retries it inside the run. Each runner of the record has a different approved per-runner label.

The pool cannot run the job `postgres-fixtures`, which needs a PostgreSQL service container: the install adds no container engine and no PostgreSQL server (the default `apt_packages` in `rust/plangraph-cli/src/runner/config.rs`). The pool therefore takes the compile half. The job `postgres-fixtures-build` makes a nextest archive of the fixture test programs, and `postgres-fixtures` on GitHub runs that archive against its service. When the pool was not handed the build, `postgres-fixtures` compiles the programs itself; after a failed build it is skipped and `ci-gate` is red. The job `helper` runs the same release build and upload on either kind of runner.

The hosted fixture build sets up Python and adds `rust/target/debug` to `PATH` before invoking Cargo. Both test steps use the same Python and `PATH` so Cargo can reuse the `pyo3` and `aws-lc-sys` build outputs and the fixture programs.

The archives built by `rust` and `postgres-fixtures-build` run in jobs on other computers than the one that built them. The archive namespace therefore gives the checkout, the build folder and the Rust toolchain one path everywhere. The runner also needs what the steps do not install on a self-hosted machine, and the canary checks each of these:

- bubblewrap with unprivileged user namespaces (the archive step fails without it; it is not in the default `apt_packages`);
- the glibc version of `ubuntu-24.04` (2.39), because binaries built on the runner run in hosted jobs;
- Python 3.12 in the tool cache, because the seeded `Python` folder is read-only. It is the only version the pool jobs set up; a test fails when a pool job sets up a version the canary does not ask for. The test shards also use 3.14, but in the merge queue they run only at GitHub. A canary that ended green while it still asked for 3.14 stays valid.

### What a pool run leaves on the computer

The build folder, `CARGO_HOME` (registry and git sources), the pip cache and pip's user packages lie in folders of the run under `RUNNER_TEMP`, which the Actions runner empties between jobs. The run restores and saves no Actions cache, uses no compiler cache, and downloads and verifies cargo-nextest again. The fixture archive and the staged helper binaries are written under `RUNNER_TEMP` too, and reach the jobs that use them only as artifacts of the same run. The job `helper` saves its release build cache on a push to `main` outside the pool, and the Python shards save none.

The following stays on the computer. Job code runs as the runner's account and can write it, so a later run can read what an earlier one left there:

- the checkout's `.git` folder: `actions/checkout` cleans the work tree, not the hooks or the configuration;
- the toolchains in `~/.rustup` and the programs in `~/.cargo/bin`;
- the Actions work folder with its downloaded actions, and the account's `~/hostedtoolcache` (the Python seed it links is root-owned and read-only);
- every other file of the home folder, including `~/.cargo/config.toml`, which Cargo still reads as a parent folder of the checkout.

For this workflow's pool jobs only merge-group runs ask for the pool label, but a label is no access control: any workflow that names it can reach the runner. An account or machine that is new for every job would remove this remainder.

## Config keys

`user_prefix` (default `runner`), `count`, `home_base` (default `/home`), `temporal_test_address` (default `127.0.0.1:1`), `apt_packages`; `[actions_runner]` `version`, `url`, `sha256`; `[python_seed]` `version`, `url`, `size`, `sha256`, `requirements_file`, `tool_cache` (default `/opt/hostedtoolcache`).

`[repository_runner]` `repository`, `user_index`, `label`.

## Not in S1 (slice S2)

- Windows side: `.wslconfig`, distro import, `/etc/wsl.conf`, the supervisor and its logon start, and `--os windows`.
- JIT config fetching and JIT trial dispatch on a branch.
- The Settings panel in the app.

The install steps of the protobuf compiler and bubblewrap restore their package files from the Actions cache (`~/apt-archives/<kind>`, key from the runner image and the digest of the checksum list in the workflow) on GitHub-hosted runners only; a push to `main` saves them after a miss and the install asks for a new package index only after an install with the image's index failed. The pool-run and hosted-cache guards let exactly those cache steps through, one restore and one save around each installer.
