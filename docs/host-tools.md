# Rust host tools: disk hygiene

See the [feeder placement report](feeder-decision-evidence.md#placement-report)
and [attended shadow comparison](operations/oversight-inbox.md#feeder-shadow).

The disk hygiene integration tests use temporary cleanup roots, a fixture process
reader, and bounded subprocesses. The Cargo fixture signals readiness after
naming its process leader and opening its build output. The fixture reader uses
observations from that child. Each CLI fixture supplies its own configuration,
state and user bus settings.
A fixture that needs a cleanup below the floor holds its device in the pressure
ledger, because `--cleanup-free-bytes` counts up to half of the filesystem only.

`host-sync --check-protoc` compiles a probe that imports
`google/protobuf/field_mask.proto` and prints its include status. It uses
`PROTOC` and `PROTOC_INCLUDE` when configured.

`host-sync --install-wsl-guard POLICY HOST` installs the WSL guard system units
and writes the configured floor for hosts with Windows memory placement.
See [the WSL rollout notes](operations/worker-disks.md#wsl-cache-guard).

Record `host-sync --check-protoc` on each worker and repeat it after installing
well-known includes that match system protoc. Temporal builds use the SDK's
vendored descriptor compiler. Verify the Dell worker build with its shared target.

Standalone `plangraph-cli` and `pg-spawnd` builds preserve JSON object order in part-credit generations so the outbox can check stored digests before replay.
The standalone `keeper_storage_schema` test target uses the same compiled binary for local and PostgreSQL CI runs.
`plangraph-cli` enables gzip decoding in `ureq` for snapshot reads and uses `flate2`
to encode [Keeper snapshot responses](keeper-snapshot-staleness.md).

Build `pg-disk-hygiene` with `cd rust && cargo build -p pg-worker-core --bin
pg-disk-hygiene --bin pg-process-cwds --release`, using the environment's shared `CARGO_TARGET_DIR`.

`pg-disk-hygiene --repo PATH --root WORKTREES --pins PINS.json --dry-run`
reports an alarm at 75% used or below 5 GiB available. At 80% used or below
10 GB available (each absolute limit counts up to half of the size of the
filesystem, and on a filesystem below 64 GB neither of the two built-in byte
figures counts for more than a tenth of it), `--apply`
reclaims ignored `target/`, `rust/target/`, `node_modules/`, and nested
`__pycache__/` / `.pytest_cache/` in registered clean worktrees
idle over 24 hours. The timer can also remove clean linked worktrees from
terminal native runs. Git probe failures keep the affected checkout. Freed
bytes include caches and worktrees actually removed. Linux reports idle clone target sizes under writer and review roots in `counted_targets`.
The main checkout, locked trees, pinned paths, `plangraph-md-sync`, keeper
`live-*` paths, active runs and process working directories are protected.
The mandatory pins file is a JSON array of absolute paths exported by md-sync;
missing or malformed protection data fails closed. Unknown run state fails closed.

On Windows the command processes registered disposable clones and accepts
`--state PATH`, `--apply`, and `--dry-run`. It writes the same hygiene
report and journal to the specified state directory. Device pressure
samples are unavailable in that report.
An apply pass also resets failed transient user units with generated run-scope or
watcher-service names after they have stayed failed for over a day. It verifies
the unit identity and transient property before resetting it. The report lists
confirmed resets and any reason the cleanup stopped.

The shared cache roots are `PLANGRAPH_CARGO_TARGET_DIR` (default
`$HOME/.cache/plangraph/cargo-target`, with home expansion and absolute-path
resolution) and `$HOME/.cache/pg-target-po`. They can be reclaimed only with no
build process running and a nonblocking exclusive lease on the sibling
`<target>.plangraph-lock` file. Spawner runs hold shared leases on that same
file; cleanup skips a leased root and holds its exclusive lease through scanning
and deletion. The lock file stays in place after release.

On approved x86-64 Linux and WSL hosts, install the pinned sccache 0.21.0 with
`plangraph setup apply --component sccache`. The installer checks both the
release archive and the executable before replacing `~/.local/bin/sccache`.
Inspect the installed binary with `plangraph setup check --component sccache`.

On managed Linux hosts, host sync installs `plangraph-sccache.service` from the
deploy manifest. The host profile projects the selected build drive's
`plangraph/sccache` directory as `SCCACHE_DIR` into `plangraph.env`. Provision
that directory and stop the previous unmanaged sccache instance before enabling
the service. Set `SCCACHE_CACHE_SIZE` in that
file to override the service's `20G` cap, then restart the service. Its compiles are [killed first under memory pressure](../deploy/oom-policy.md#who-is-killed-first).
The service uses the pinned static binary and requires unprivileged user
namespaces for the daemon's executable restriction. Host writers and fast
checks use the build account that owns the service socket.

After the service starts, run `plangraph setup apply --component sccache-client`
as the build user. It updates the default Cargo home, backs up the original
config, and removes the old cache directory, size and error suppression from
Cargo's `[env]`. It also removes the old managed startup guard from Cargo's
`SCCACHE_ERROR_LOG` setting so a tool that supplies a private socket and cache
directory can start its own daemon. Verify the migration with
`plangraph setup check --component sccache-client`. Remove any exported
`SCCACHE_IGNORE_SERVER_IO_ERROR` and `SCCACHE_LOG` from the build environment.
Retire the temporary Cargo launcher if it overrides `CARGO_INCREMENTAL` for
pool slots. A separate `CARGO_HOME` needs the same Cargo client settings.

Managed clients use the daemon's Unix socket below the systemd user runtime
directory and run rustc in the client process. Managed Rust launchers set the
startup guard on their Cargo commands. If the service is unavailable, those
commands fail with a cache connection or startup error. The launchers use the
checkout root to normalize paths in Rust cache keys. `SCCACHE_BASEDIRS` can
override that root or supply absolute roots for direct Cargo commands. A crate
that embeds its Cargo manifest or build output paths keeps those paths in its
cache key.
`plangraph oversight run --check cargo.cache` reports hits, misses, hit rate
and error counters for the local service since it started. A missing connection
raises `oversight.blind`. An error count above zero opens a cache finding.
Workers collect the same line through `plangraph-sccache-check.timer` every five
minutes. Oversight uses that interval to check whether the timer is late.

For a cross-worktree trial on an idle host, set `PG_CACHE_CHECKOUT_FIRST` and `PG_CACHE_CHECKOUT_SECOND` to the absolute paths of two clean checkouts of the same head on the build drive. From `rust/` run
`cargo test -p plangraph-cli --test sccache measure_sccache_across_worktrees -- --ignored --nocapture`.
Keep both exit statuses, times, target sizes and cache counter differences with the output.

For a controlled comparison, reserve an exclusive build slot on the approved host. Register pinned tools, clean checkouts, workloads, a dependency snapshot and load and disk thresholds in a JSON manifest. Set `PG_CARGO_REUSE_MANIFEST` to its path before running the ignored `controlled_lane::measure_cargo_reuse_controlled_lane` test.
Keep the sample journal and paired summaries with the manifest. Attach deployed writer and seat receipts separately.

The CLI workflow fixtures use `shlex` as a dev dependency to verify the
quoting of pytest node IDs in `PYTEST_ADDOPTS`.

The shared target cap defaults to 32 GiB per root. A valid
`PLANGRAPH_CARGO_TARGET_CAP_GB` value takes precedence over the host file
`cargo-target-cap-gb` in `$XDG_CONFIG_HOME/plangraph` (default
`~/.config/plangraph`). Both take a nonnegative GiB value. Above the cap, routine
post-run trimming removes the oldest idle incremental sessions and stale
`build/<crate>-<hash>` variants, keeping the newest compile unit and run unit per crate and profile.
It stops at the cap. Candidates must be idle over one hour; recent, unknown and sole variants survive.
`pg-disk-hygiene --repo` also checks the main checkout's own `rust/target` once
idle for 24 hours, identified by Cargo's `CACHEDIR.TAG` or `.rustc_info.json`.
The cap triggers reclamation. Protected artifacts may keep usage above it.
When the configured target moves, hygiene also checks the original
`~/.cache/plangraph/cargo-target` and its pool with the same per-slot leases.
The timer checks each candidate's owning path against process references and
rechecks protection under its lease immediately before removal. A live build
protects its own target while unrelated idle candidates can be reclaimed.
A pool slot's lease record names the holder's process id and, on Linux, its process namespace.
A process id from another namespace, for example that of a sandboxed caller, says nothing here,
so the slot's file lock decides for such a record: while the lock is held the slot stays leased,
and once it is free the record is removed and hygiene treats the slot as idle.
Linux hygiene reads the lease from a bounded regular-file descriptor and keeps the target if that fails.
Discovery checks marked `preflight-cargo-*` targets beside the configured
shared target and recognizable test directories under scratch. The selector's in-directory
lease protects active affected-test runs.
The keep report can include active Cargo allocations beyond the shallow cache scan.
The cleanup CLI tests plant an idle cache in a separate writer checkout and
verify that a fixture run reclaims its own idle target while leaving the
inherited writer root untouched.
Linux disk hygiene, target trimming, worktree sweeping and reaping share the
same observable process inventory. Any readable cwd, executable, descriptor, mapped file or Cargo
allocation keeps its tree. The report records unreadable tasks by PID and
process name in `unreadable_processes`, with the total in
`unreadable_process_count`. The service rechecks process evidence, leases, pins
and run ownership at removal. The scanner skips kernel threads and exited
tasks, including those that become zombies during the scan.
Outer-drive cleanup combines target and build locks with inventory evidence. It reports unreadable
foreign tasks and keeps targets with any user's readable references or the cleanup user's missing evidence.
Hand-writer cleanup reports the PID and name of an unreadable process that
blocks its account-wide check. It accepts missing fields from recognized
session helpers and still uses any readable references they supply.

Host-sync installs `pg-process-cwds` with the other user binaries. Its `--hygiene-references` reply encodes
absolute paths as byte arrays. Scheduled Cargo cleanup puts its colon-separated roots in
`PG_HYGIENE_ABSOLUTE_ARGUMENTS`. Version 2 deduplicates existing paths under those roots and keeps arguments naming parked output at its vacant original path.
It resolves relative arguments from the process cwd and maps bind aliases even within its own namespace.
Overflow returns version 1 with `argument_overflow`. This keeps Cargo output but allows other scheduled checks to continue.
The legacy cwd and `--references` modes provide paths, the build
flag and the unreadable process count. Readable observations remain usable. A failure to read the proc
filesystem or decode an explicitly configured helper response still prevents cleanup that needs this
evidence. `PG_PROCESS_CWD_READER` can select an equivalent absolute path for explicit reader mode.

The inventory reports Cargo and rustc target arguments alongside both Cargo target environment variables. Drive pressure requires readable evidence from the account's live session helpers.

### Temporary filesystem quota cleanup

Hygiene checks the account's temporary directory and literal `/tmp`. Test layouts
under `pg-affected-*`, `pgtest-*`, `pytest-*`, `.tmp*` and `tmp*` can be reclaimed
when the tree has a recognizable producer artifact or pytest layout. Legacy
scratch families include `pg-*`, `memgraph-*`, `native-writer-e2e-*`,
`alphafix-*`, `tmp.*` and `run-*`. A legacy entry that also matches a test
family needs the test layout. The scratch walk keeps Git repositories,
including nested ones. Selector scratch with a lease must pass the producer's
lease checks. Every scheduled
removal has a 24-hour minimum idle window, measured across the removal tree.
The built-in project protections include `basic-analysis`. The feeder reads the
same built-in names and [never starts a writer](writer-feeder.md#what-is-taken-first)
for them.

### Host deletion release

The first Linux pass writes `disk-hygiene-delete-preview.json` in the state
directory. It lists paths and estimated bytes in descending size order, and
the ordinary report gives the total as `would_free_bytes`. Review the list
before setting `PG_DISK_HYGIENE_DELETE=1` in the host's
`disk-hygiene-service.env`. Deletion requires this setting, an existing preview
and the unit's `--apply`. A normal preview exits zero and routes any disk
pressure alerts for the affected mounts.

Every invocation with a usable state destination replaces
`~/.local/state/plangraph/disk-hygiene.json` and appends `disk-hygiene.ndjson`.
Collection failures write `alarm:true` and `error` and exit nonzero, replacing
stale healthy reports. A row that would take `disk-hygiene.ndjson` past 50 MB
first renames it to `disk-hygiene.ndjson.1`, replacing the previous one; read
both files. A row goes out in one write that starts on a line of its own.
Nothing is cut from the journal: a row that ends short stays as a broken line,
followed by a line break where that byte still fits, and whoever reads the
journal skips and counts such a line. The next row written after that stands on
its own line. The command prints, and so the unit
journals, one JSON line: `started_at`, `dry_run`, the counts `actions`,
`skipped` and `kept`, `freed_bytes`, `would_free_bytes`, `error` and `report`,
the path of `disk-hygiene.json`. Read the paths and reasons from that file.
A pass ranks candidates until 180 s, starts its first removal before 240 s and
ends by 900 s. A check that meets its deadline keeps that one candidate as
`run_budget`; candidates whose turn comes after the ranking deadline are ranked
last and checked at removal. Each repository identity read has the 30 s Git
limit of the cleaner and ends by the deadline of its stage, 180 s, 240 s or
900 s. Every probe before a removal ends by that deadline too. The last step
asks it again, notes the first removal and removes. A read that runs out of time
is `run_budget` in every stage, maintenance included. The order of a pass, its
partial result and the scan it keeps are in
[disk hygiene under its time limit](disk-hygiene-scan.md).

What no limit of a call ends, one hard stop ends. The run that the unit manager
starts itself (`SYSTEMD_EXEC_PID`) and that applies removals starts a watchdog
with its pass deadline; a preview or a run by hand does not. 30 s after the
deadline it writes one row to the journal and then to stdout, also when stdout is
closed, with
`budget_exhausted: true`, `hard_stop: true`, the `stage` it stopped in and the
freed bytes counted so far, a lower bound. `disk-hygiene.json` keeps the last
complete report. Only one of the pass and the stop writes a row; a row that
cannot be written within another 30 s is given up. It then exits 0. The unit's control
group (`KillMode=control-group`, the default) ends the Git children, and locks
end with the process. The next run continues a half removed build output and
records an ended work copy whose directory is already gone. `--state DIR` overrides the
destination. An unwritable
state directory is a hard error. `--apply --dry-run` is refused.
The report lists active remote receipts and local runs with no checkout in
`skipped`. A pathless local run still protects its own run directory.
A missing run record is counted in `missing_run_records` and its directory stays,
including any delivery marker. Symlinked run directories contribute their live
records, and dangling run-directory links are reported as missing records. An unreadable or malformed existing record
stops cleanup.
Per-run Cargo targets inside a pool participate in the existing idle sweep.
A live run, a lease, readable process references or a young target keeps the
target. The pool's warm slots keep their existing capacity policy.
Run-end removal of private writer, review and disposable fast-check targets
checks process references while the target lease excludes a competing build.
If the inventory shows an open file, a working directory or a Cargo reservation
in the target, the target stays for the next idle sweep. Recognized legacy
`fc-*` targets directly under the configured Plangraph cache and the legacy
home cache are eligible after 24 hours idle even
when the disk is above its cleanup floor. The synchronous post-run cap pass
defers shared-target eviction when a readable process name identifies a build
tool, even if its paths are unreadable, or when a process references the target.
[Shared-cache busy check](../rust/worker-core/src/disk_runtime.rs#L295).
Removing a disposable target leaves its sibling lock file in place so clients
that opened it continue to coordinate on the same inode.

`pg-spawnd host startup-writability` reports run-root and Cargo-target
writability independently of the sampler's build hold. Build placement still
checks the hold before admitting a Cargo child.
[Startup probe](../rust/pg-spawnd/src/host_tools.rs#L73-L78).

### Project protection and removal journal

Add exact repository names and absolute path globs to the JSON array at
`$XDG_CONFIG_HOME/plangraph/protected-projects.json` (default
`~/.config/plangraph/protected-projects.json`). This list adds to the built-in
project protections. An absolute glob covers its resolved directory prefix as
well as the configured spelling. A protected Git owner keeps linked worktrees
at other locations. A protected repository in a run record keeps its per-run
Cargo target after the run ends. Invalid site protection data blocks cleanup.

The hand-writer reaper requires the site list and at least one observed process
working directory for both clones and Cargo caches.
See [scheduled hand-writer cleanup](pg-reap.md#scheduled-hand-writer-cleanup).
Disk hygiene also reports and reclaims idle hand-writer caches per pressured device, in preview and apply mode.
Ended-run process cleanup uses this policy to reject protected enrollment roots
and candidate paths. See [ended run processes](operations/worker-disks.md#ended-run-processes).

Dry runs report eligible paths. Actual filesystem removals write to
`cleanup.ndjson` in Plangraph state. Records contain `path`, `repo` (null
for unassigned shared caches), `rule`, `time`, and `event`. A
`removal-started` row is written before the operation, followed by
`removed` or `removal-failed`. A start row without a result marks an
interrupted or unconfirmed removal. A removal also first drops the stored
[Cargo target size](operations/spawner-disk-admission.md#cargo-target-size) of
every directory holding the path.

The disk hygiene timer checks terminal native worktrees in run state and on
configured worktree mounts. A clean checkout (ignored files inside `__pycache__/`
and `.pytest_cache/` aside) registered to its recorded
repository can be removed after three idle days if its HEAD is reachable
from a local origin tracking branch, including a pushed lane. A recorded
ended or merged work copy can skip the idle window. So can an ended native
run with no live recorded processes and a tip contained in local
`origin/main`. A detached native checkout needs a recorded final tip that
differs from its starting base.

The sweep checks publication and HEAD again before removal. Process and unit
references, writer locks, nested mounts and pins protect the checkout. It
resolves unit paths before checking checkout aliases. A failed or incomplete
process inventory stops the run-worktree sweep. During a work-copy registry
outage, the sweep reports the error and checks idle legacy run directories
using local Git, ownership and complete process evidence. Run records and
refs remain for the approved reaper. Retire the old site-local scheduled reaper
after verifying the Rust dry run.

When release-build admission measures a disk shortage, host-sync reuses
the run ownership checks to reclaim tagged Cargo targets from terminal
worktrees and private run pools. The pass preserves the checkouts and records.
It also inspects finished hand-writer caches using the sweep timer's
report-only default and host opt-in. The release report can record verified
run-cache removals alongside hand-writer proposals. See
[scheduled hand-writer cleanup](pg-reap.md#scheduled-hand-writer-cleanup).

Install the service and 30-minute timer under `~/.config/systemd/user/` and the
binary under `~/.local/bin`. Set `PG_REPO`, `PG_WORKTREES`, `PG_PINS` in
`~/.config/plangraph/disk-hygiene.env`. Review dry-run output before enabling.
Repeat `--root` for additional worktree roots. Configured worktree mounts and
existing state worktree roots are included automatically. Each filesystem is
compared with its own thresholds. An unavailable root raises the alarm while
the other filesystems are still swept. Set `PLANGRAPH_SPAWN_STATE` when records live
outside the default state directory.
Threshold options are `--alarm-free-bytes` (default `5368709120`, 5 GiB) and
`--cleanup-free-bytes` (default `10000000000`, 10 GB). Use
`--shared-target-cap-bytes` to override the configured cap for one invocation.
On a filesystem below 64 GB the default of an option that is not given counts for
at most a tenth of its size; a given value stands, also when it equals the default.
These options take byte counts. Alarm must be positive and no larger than
cleanup. JSON reports `free_bytes`, never a usage percentage.
Rule 7.1 requires at least 5 GiB free to start any writer/run on every host and
stopping at 2 GiB free. The spawner owns admission and runtime stopping;
this timer reports pressure and reclaims idle rebuildable state.
Live deployment is separate from repository validation.

The daily `pg-worktree-sweep.timer` runs hand-writer cleanup before the
`pg-worktree-sweep --reap` approval report.
Install its service and timer, the binary, mint a mode-0600 unscoped `sweep`
token at `~/.config/plangraph/sweep.token`, run `deploy/bootstrap.sh` to create
`~/.config/plangraph/disk-hygiene.env` (with `PG_SWEEP_CLAIMS_READER`, `PG_URL`,
`PG_TOKEN_FILE`) and `~/.config/plangraph/pins.json` when the token file exists,
and inspect a dry run before enabling; see [pg-reap](pg-reap.md#live-merged-worktree-sweep)
for live protection authority, restore records, and remote-deletion opt-in.

## pg-repo-sync

`pg-repo-sync` discovers direct children of `$HOME/code` with a `.git` entry,
including symlinks. Missing HOME or code directory is silent success. Repeat
`--root DIR` or `--repo PATH` to select checkouts; explicit labels stay as passed.
It fetches origin and silently fast-forwards a clean default branch. Alerts exit 1
and use only `detached`, `other-branch:NAME`, `tracked-changes`, `diverged`, or
`fetch-failed`, including defensive probe failures. No timer is installed here.

`--check-config --host ID --allow-name NAME --allow-email EMAIL` checks local
`core.bare` and identity overrides without writes; repeat allow flags as needed.
Absent overrides inherit the host identity. Drift reports host, path and escaped
values. Add `--sync` to also sync. All inherited `GIT_*` variables are removed.
Explicit paths require their own `.git` and matching Git top level, so a nested
path cannot fetch, merge or inspect config in its parent repository.
Every Git and systemd query is bounded to 60 seconds (lower with
`PG_REPO_SYNC_TIMEOUT_SECS`, minimum 1). Sync fetches origin with prune on every
run, regardless of disk usage; there is no `--apply` mode in this tool.
Running system and user service WorkingDirectory paths (including descendants
of a checkout) protect it from sync. Missing or unreadable unit information
fails closed with a `SKIP` report. Config-only inspection remains read-only.
Repeat `--exclude PATH` to skip a checkout (canonical paths match symlink aliases),
or create `.repo-sync-pin` in it. Both report `SKIP` before any Git operation.
No sync timer is installed or enabled by this change; deployment remains separate.
Systemd's optional-directory `!` marker is decoded; a missing optional directory
cannot protect a checkout. User-manager `~` resolves to HOME; unresolved system
manager homes fail closed. Unreadable unit protection also returns exit 1.

For a dedicated orchestration checkout, add `--refresh-prs OWNER/REPO --notify
/absolute/path/to/notifier` to a single explicit `--repo PATH` sync invocation.
After each successful sync it probes all open `batch-ready` PRs, including drafts,
for conflicts with the new main. Config-only inspection requires `--sync`.
The existing sync protections still apply. Deployment must arrange invocation
on main updates; this change does not install an event listener or timer.

The same sweep is available as `pg-repo-sync refresh-prs --repo PATH --github
OWNER/REPO --notify /absolute/path/to/notifier`. It fetches main once, validates
listed PR heads against origin, and merges that main snapshot in disposable,
detached worktrees. Origin and OWNER/REPO must identify the same repository.
Forks are reported for operator handling. Git's checked-in merge attributes
resolve union paths; other conflicts add `needs-update`, report their paths to
the notifier's stdin. Each failed PR reports `ALERT #N ...` and
makes the command exit 1 while other PRs are still processed. A clean merge is
dropped with its worktree: the sweep never pushes, so a part head behind main is
not re-merged and its CI is not rerun on every main move. The train that takes
the part merges main once, right before its full run. The
notifier is one executable, without shell evaluation; delivery failure exits 1.
Git writes retain normal hook/runtime behavior, without the inspection helper's
hook suppression or its query timeout. No credentials or Git config are changed.

The PR conflict probe uses the shared cleanup policy before creating a
disposable checkout. On hosts with a configured work root, probe checkouts use
the repository's managed `review` directory. The cleanup journal records
removal, and a refused cleanup retains the registered checkout.

Hook discovery follows each selected checkout's effective `core.hooksPath`
(including inherited and relative paths) and symlinked hook files into their
owning checkout. Targets outside `$HOME/code`, such as a dedicated
`plangraph-hooks` checkout, are included recursively and printed as `HOOK` lines.
Running service WorkingDirectory, ExecStart executable and FragmentPath
checkouts are also listed as `UNIT` lines; existing live-unit protection still prevents their automatic fast-forward.
Pinned and excluded checkouts are not inspected for hook targets.

The `preserve` integration target exercises the repair command directly.
The regular sync target and the repair target share the repository fixture.

During host recovery, run `pg-repo-sync --repo PATH --preserve-tracked` on the
specific checkout. It prints a `RECOVERY` branch that retains the original HEAD,
index, and tracked working files before a fast-forward. The command refuses
divergence, missing recovery evidence, and concurrent tracked changes. Use
`git show RECOVERY_REF:PATH` to inspect saved working content, or
`git show RECOVERY_REF^2:PATH` for its staged version.

Pre-push prints its own checkout HEAD before evaluating pushed refs. If its
locally fetched `origin/main` contains a missing commit older than 24 hours,
it refuses with a stale-checkout diagnostic and the `pg-repo-sync --repo PATH`
repair command. A cached upstream tip older than a day is fetched before
judging freshness;
an unsuccessful refresh refuses the push. Missing commit ages follow main’s
first-parent history, so recent merges of old topics do not cause false alarms.
An old HEAD with no missing upstream commits is current. Gate changes in a topic
branch take effect in the shared hook checkout after they merge into main and that checkout syncs.

See [Fleet series history](fleet-series.md) for sampler deployment and retained readings.

### Package host readiness

Run `pg-host-readiness --project PATH --registry FILE --state DIR` on each
candidate. The registry's `self` entry sets the recorded host. See the optional [credential isolation probe](host-readiness-credential-probe.md). The default
sandbox is `workspace-write`, matching the native Codex writer. The tool
checks configuration trust, login, CLI version, and sandbox startup in a
temporary directory. After startup succeeds, it commits in both a linked Git
worktree and a packed local clone. For pinned Rust checkouts it also checks
[Cargo toolchain readiness](TESTING.md#fast-writer-l2-and-pr-checks). The probe gives the sandbox writable access
to the Git directories for each checkout and fails admission if either commit
fails. For writers launched in a standalone local clone, prepare the checkout
with `pg-host-readiness --clone-writer SOURCE DESTINATION` before running
readiness. This transfers objects into the destination without hard links or
alternates, including when the source itself is a local clone. The probes make
no model call. Use `--scratch-root` for a
filesystem matching the intended worktree. The default is the process's
temporary directory. A scratch filesystem with less than 10 GiB available
reports `tmp_low` before running the sandbox probes.
Readiness accepts configured hooks
with an entry in the user's Codex `[hooks.state]` for the existing source file
and handler. The configured and canonical project paths identify the same
source file. Path comparisons use platform separators. On Windows, native and
verbatim path spellings are accepted.
Codex checks the stored hash at execution. Operators
can also list exact hook commands in `$XDG_CONFIG_HOME/plangraph/codex-hook-allowlist.json`
(default config root `~/.config`). The file is a JSON array of strings. Unknown
hooks and plugin configuration cause a failed check.

In text mode the tool prints `READY` on success and `MISSING` with the check failure on exit
1. It writes both results to
`DIR/package-readiness/HOST/workspace-write.json`. Make each host's latest
record available under the placement command's state directory. `pg-package-host`
placement refuses missing, failed, future-dated, and older-than-120-second
package-readiness records and records for a different host or sandbox. Remote capacity samples come from the
same state directory's `fleet/HOST.ndjson` history.

The structured `--json` report and the saved record include `sandbox_ok` and
`sandbox_error`. Native placement excludes hosts with a failed probe and verifies
startup again on the selected host before creating a worktree. A startup
failure reports `sandbox_unavailable` with the probe diagnostic. The operator
can then review the bwrap AppArmor profile or the user namespace sysctl.

### Three-host writer and review rollout

Use `hosts.json` as the source for placement. Give each target its own host
entry, current main checkout in `repos.plangraph.root`, role-specific
reservations, and memory floor. List the repository IDs approved for SSH
transport in the registry's `public_repos` field. A workstation WSL entry uses
`os: linux`, the Windows SSH endpoint in `ssh_target`, and the distribution in
`wsl_distro`. Set `env.PATH` to the guest's Linux tool path, including the
directory where `pg-spawnd` is installed. Placement, readiness and status
probes carry that PATH through `wsl.exe --exec` and send a JSON step plan on
stdin. Install the matching `pg-spawnd steps` runner on the guest before using
the route. When a registry entry sets `env.PATH`, Python WSL step plans fill
in unset `PG_URL`, `PG_TOKEN_FILE`, `PLANGRAPH_HOST_NAME`, and
`CLAUDE_CODE_SHELL` from the guest's `plangraph.env`. Set `PG_TOKEN_FILE` to an
absolute or home-relative path on the guest. Doctor `skip` rows leave readiness
passing when the remaining checks pass.

Set `placement_fallback: true` on the orchestration host to rank it after ready
workers. Among ready worker hosts, placement uses free memory above each
host's floor. The run record includes the selected host and placement reason.

After merge, install the matching spawner and `pg-host-readiness` binaries on
the three hosts and ensure noninteractive SSH can find them. Configure the
registry on each host so `self` names that host. `host-sync --install-release`
refreshes both projections and installs role-scoped user units during release
activation. It installs the `plangraph` binary used by the live-page gate and publisher. `host-sync --check-release` reports manifest unit
members and explicit unit copies. After a registry-only edit,
run `python3 -m plangraph.fleet_sync genconfig write` to refresh them immediately.
Host sync, Oversight, and the flow snapshot share the deploy role resolver.
It reads `PG_HOST_ROLES`, then the `host-roles` config file, then the local
registry entry's `env.PG_HOST_ROLES`.
Role files, the registry, and the generated host projections share
`${XDG_CONFIG_HOME:-$HOME/.config}/plangraph`.
When a host entry supplies `state_dir`, the generator includes it in both published host files. Remote `ps` uses `genconfig sources-or-empty` for a bounded lookup of the checkout and state directory in `hosts.json`.
The lookup checks `PATH` and the user installation and checkout release
directories when the installed launcher has supplied no helper path.
Restart the affected spawner units. Run
`python3 -m plangraph.spawner.host_ready --json` on each placement origin.
Confirm each host reports a trusted checkout, matching main SHA, working
tools and login, a pre-push test interpreter (the checkout's `.venv`, else
`PREFLIGHT_PYTHON`, else `python3`, resolved as the hook does) with `pytest` and `xdist`, the probe process's umask and the `UMask` of the host's
session `.service` unit (when it has one) keeping the group and other write bits clear, and no failures. Refresh the `host_ready` readiness record before its
ten-minute freshness window expires, and the `package-readiness` record before
its 120-second window expires.

The deploy manifest assigns the `host-ready.service` and `host-ready.timer`
user units to the keeper role. Install the files from `deploy/host-ready/` in
the orchestration user's `~/.config/systemd/user/`, run `systemctl --user
daemon-reload`, then enable `host-ready.timer` with `systemctl --user enable
--now host-ready.timer`. The timer starts a sweep 30 seconds after boot and
60 seconds after the previous sweep ends. Each sweep runs
`python3 -m plangraph.spawner.host_ready` for all registry readiness candidates
and writes `~/.local/state/plangraph/host-ready/<host>.json`. Check the schedule
with `systemctl --user list-timers host-ready.timer` and individual results
with `journalctl --user -u host-ready.service`. Check each host file's `ok` and
`checked_at` fields before relying on it for placement.

Submit a writer and a review from a placement origin and verify both run types
land on the remote Linux worker and on the workstation WSL. Record the run IDs
and selected hosts, then attach a 24-hour sample showing work on all three
hosts. Review requests send their exact base and head as a `diff_ref`.
Unpublished commits in approved public repositories are transferred in a
temporary Git bundle, so testing this path requires no push.

### Fleet worker liveness and maintenance

Run `pg-spawnd worker-liveness --deliver` from the
placement coordinator once per minute. It probes SSH and Tailscale for the
worker and workstation SSH entries in the fleet registry. Set
`PG_TAILSCALE_PEER` in a host's registry `env` if its Tailscale address
differs from the SSH hostname. The SSH result governs placement because
launch uses SSH. The recorded Tailscale result helps diagnose a link failure.

The first missed SSH probe outside maintenance blocks placement and `pg alerts` lists an open
finding with the affected run IDs. The probe combines the coordinator's
placed run records with the last available remote inventory. Recovery clears
the finding and records which runs to check. Placement continues to apply its
regular readiness checks after recovery.

An operator or router with coordinator state access can use
`pg-spawnd worker-maintenance HOST END_UNIX_SECONDS` to block placement
immediately. Misses during that window are recorded for host health without
paging routing. A successful probe at or after the end clears the placement
hold. A host that still fails remains unavailable. An inventory-only host
needs an active worker configuration before it can receive placement.

The versioned `pg-worker-liveness` service and timer use a coordinator
`worker-liveness.env` with
`PLANGRAPH_SPAWN_STATE`, `PG_URL`, `PG_TOKEN_FILE` and
`PG_HOST_LINK_SENDER`. Use a Keeper system or router principal and place
both updated binaries on the service PATH. The liveness command delivers
through the host-link watchdog outbox and retries pending events. Events
with a permanent payload refusal move to `watchdog/rejected`. Use one
coordinator timer for the fleet to avoid redundant SSH monitors. A failed pass
names each undelivered alert with the exit code of
`plangraph host-link-deliver`; its output is not repeated.

### Oversight handoff

The keeper runs oversight every minute. The [inbox guide](operations/oversight-inbox.md) covers schedules,
fleet collection, cause rollups, acknowledging the opening you inspected, deletion candidates and the failed-unit baseline.
The fleet inbox uses each reporting host’s registry for ownership. Findings stay visible if that lookup fails.
For `plangraph-keeper.service`, `timer.noisy` reads errors from every journal line. The guide also covers
`units.service-failed` (one line per failed manifest unit) and `keeper.waiting`, which replaced the Python oversight-check unit.
[`sessions.waiting`](operations/oversight-inbox.md#sessions-waiting) reports a project that stands still. A failed
unit of the manifest is named also when its file is gone. `keeper.fleet-projection` checks the complete published snapshot up to 256 MiB. A forced `oversight run --check host.load` neither files
nor clears the overflow finding and takes up no line to send. On workers, `plangraph oversight run --check
feeder.notice` reads persisted feeder counters and warns when a current host and notice kind spans 24 hours. See the
[feeder state and recovery rules](writer-feeder.md#scheduled-shadow-decisions). If the host registry is unreadable,
`feeder.error` still reports failure events and flags incomplete idle-place coverage. `feeder.silent` and
`hold.unowned` continue to check the local timer and hold state. The oversight sources are kept in `rustfmt` form, which the format check of the pull request enforces.

`feeder.error` also reads the recorded ticks in `feeder/shadow.json`, dry ticks
included. When every recorded tick has ended in an error for 15 minutes it raises
one urgent finding with the last reason; one tick that decides again clears it.
Oversight uses the shared writer capacity codes for routine placement refusals,
including destination load and CPU pressure.
A `feed --once` that stops at a refused `plangraph.env` is recorded there too, and
`oversight` still runs on the lines of that file that the reader accepts.

On the keeper host `landing.queue` reports a [land-queue tick](land-queue.md) that cannot
read a source or does not run, and `ci.waiting` reports a [CI job that no runner takes](ci-waiting.md)
once two hourly runs see it.

`plangraph oversight run --check feeder.shadow` also reads the start record
`feeder/starts.jsonl` and the status files kept from aged-out rows in
`feeder/permitted-starts.txt`. A live feeder writer whose status file is in neither
is an urgent finding. A `pg-feeder.timer` active for ten minutes without a shadow
record in the last ten is a warning. A shadow history that cannot be read does
not show that the unit writes none. An unreadable start record or timer state
makes the pass incomplete. See the [feeder decision evidence](feeder-decision-evidence.md) for pick-store faults.

On the keeper host, `plangraph oversight run --due` evaluates local spawner run
records, native writer push refusals, failed jobs on open main-bound PR heads,
missing or invalid [full host-suite receipts](spawner-seats.md#full-host-suite-evidence-for-integration), and failed user units.
The check groups failures by normalized reason over 24 hours. Failed units stay visible until recovery.
An unreadable source produces a blind finding.
Unreadable native runs or quota windows report partial coverage while readable entries
contribute evidence. Missing session measurements preserve findings without a fresh reading.
The Claude census reads job state and transcripts from `CLAUDE_CONFIG_DIR`
when it is set, defaulting to `~/.claude`.
Unresolved forge comparisons and individual unit errors also leave their
observations partial. The runner still publishes findings it can establish from
the remaining heads or units.
Keeper health checks the endpoint's status and compares schema versions when
the response supplies an applied version. The quota hold check reads
`quota-pause` from the configured spawner state directory.
Repository checks use `PG_REPO` or `~/code/plangraph` independently of the service directory.

The keeper host's `ci.variables` check reads the GitHub Actions repository variables for the
checkout's `origin` every 30 minutes. It reports each missing variable among `LAND_CREATOR_ID`,
`CI_SELF_HOSTED`, and `CI_SELF_HOSTED_WIN`. It reports a blind finding if it cannot read the
origin or list its variables. With `CI_SELF_HOSTED=1`, it reports the age of an expired queue
pool offer or a missing offer when a publisher is configured. The observation records presence
and age. Run `plangraph oversight run --check ci.variables` from the repository to refresh the
check.

To link a fix, copy the finding's `evidence.signature` from the JSON inbox into
the open keeper item's description or note on a line beginning
`Friction-Signature: `. The same line in a `plangraph lessons seen` note
acknowledges a known recurrence. CI Watch's open fix items also cover their
matching jobs. Use `plangraph oversight ack ID --item KEY` to acknowledge a
finding in the local inbox.

Train failure attribution can also use named failures in the local CI Watch
ledger that match a train part's frozen PR and head.

Resume digests can call `plangraph oversight inbox --role overseer --open`. The hourly `runs.failure-reasons` check
prints daily totals and per-host counts from the configured spawner records in that inbox, including for
`attended-impl`. It reports missing run inventories and invalid terminal records as coverage gaps. New fix lanes
attach to the experiment's active Keeper goal. The same goal registration check is used for the standing main CI goal.
See the [run failure reasons experiment](specs/RUN-FAILURE-REASONS-WATCHED-AND-FIXED.md) for the Keeper item rules and
measurement. CI Watch sends same-attempt Rust timeout advisories to this inbox after a successful CI run. The finding
includes the run, attempt and test timings. Handoff checks can call `plangraph oversight handoff-check`, which exits 2
and prints unresolved findings when friction is unacknowledged or coverage is incomplete. The status card of a session
is checked by the separate release binary [`handoff-check`](fleet-sync.md#handoff-check), which `host-sync` puts on
`PATH`. The inbox also holds a [live-page alarm](../deploy/README.md#live-page) that could not be delivered, as
`live-page.alarm-command` or `live-page.keeper-incident`.

For a green PR into main, the inbox and resume digest print
`READY <pr> <head> since <time>: merge?` after an hour with both exact-head
acceptance and green required checks. Readiness uses the landing gate's configured
single-seat policy when evaluating acceptance. Check queued pull requests against
the [landing rules](../AGENTS.md#branches-and-landing).
`plangraph land-train waiting --repo DIR` reports the
current state and age of the repository’s accepted heads, including those with
draft, red, conflicting, or missing pull requests. An acceptance voided by
policy is queued for native recheck on its owning worker. Without a local
owner, the finding links to a durable review request for manual dispatch.
A green PR remains pending while the forge computes mergeability.

`plangraph pull-requests` reads acceptance receipts with the code of the `pr.ready` check. It also reads the approval
files `approval-<sha>.txt` in the folder `reviews` of the common Git directory. An unreadable record does not end it.
`oversight/timers.toml` lists `plangraph-pull-requests.timer`,
so `timer.failed` and `timer.late` cover it.
It also lists the templates `pg-quota-facts@.timer`, with a period of 5 minutes,
and `plangraph-claim-heartbeat@.timer`, with a period of 45 minutes. On the keeper
host the same two checks cover each instance of them that the service manager lists.
A template without an instance reports nothing, and host sync enables none.

The legacy `alpha.intake` check reports writer heads that have waited 15 minutes outside alpha,
merge conflicts immediately, and red joined checks. Malformed rows make the
observation incomplete while valid rows still produce findings. The feeder check reports writer places
that have sat idle alongside ready work for 15 minutes. Idle spans under
different names for one host are joined through any intervening spans. Ticks
consumed while the registry is unreadable interrupt idle coverage.

Owned fast checks wait up to 900 seconds for a warm slot by default. Set
`PG_FAST_CHECK_SLOT_WAIT_S` to 0 through 7200 whole seconds. Interactive checks
without a wait setting can use a temporary target when warm slots are busy.
The shared Cargo pool uses CPU, memory and disk capacity. Admission records
name the lock, holder PID and run. Final records include milliseconds waited.
Dispatch applies each host's memory floor and load threshold, ranks eligible
hosts by CPU load and pressure, and records the placement reason. Exit 75 or a
completed `host_busy` result can retry on another eligible host. Exit 76
reports a timeout on a loaded host and preserves the red receipt in the
scope of the check. The `cargo.queue`
oversight check reports a host when an active wait exceeds five minutes, a
finished wait exceeds ten minutes, or the last hour's wait time exceeds build
time. For long active waits it includes the waiting runs, lock holders and
available local CPU, RAM and disk readings. Queue reads expire inactive
records after seven days and preserve usable samples alongside unreadable rows.

`ci.main-red` measures required job failures from the attempt's conclusion. [CI Watch](ci-watch.md#main-freeze-handler-and-batch-failures) evaluates unfinished attempts.
`run.priority` lists active run processes above [agent priority](operations/run-priority.md).
The `merge.open-overdue` oversight check names every key that is still open,
claimed or in review 2 hours after its whole `Plan-Item` reached main
([how the scheduled pass closes](keeper-operations.md#check-the-list-then-lift-the-marker)).

### Items in review

The `item.review` oversight check reads the items in review every ten minutes on
the keeper host, whichever way they entered that state. The head of an item is the
newest commit that the evidence of its current epoch records, else the
`Closes <key>@<sha>` that its note names. An imported decision that moves an item into review
records no commit evidence, so the Keeper keeps its `Closes` line in the note
(`Legacy move (epoch N): ...`); items imported before that hook lack it. For a lane with a head and a review tier
other than `none`, the check starts `plangraph review` once per head, in its own
user unit, in the first registered checkout of the project or its track that holds
the commit. A start marker under `~/.local/state/plangraph/item-review/` keeps a
killed pass from starting it twice. It starts at most six reviews in one pass.

A lane goes back to open when it has no head, or when it has been in review for 30
minutes without a running or finished review for its head. The 30 minutes start again after a
started or observed review, and an item waiting for a start slot is not overdue in that pass. An
orphaned run and a
review that names no item do not count. The `review_return` Keeper verb (roles
router and system) refuses when the item's update time, head or verdicts changed
since the check read it. Else it writes `Back to open (epoch N): <reason>` into
the note and releases the claim as an ordinary release does. The check raises one
urgent finding to the attended implementer, also when the answer to the return was
lost. The verb's one-transaction write is shared with the
[lift verbs](keeper/lift.md). One pass returns at most ten items.
Questions, operator tasks and goals are
left alone. When run records cannot be read, the check starts and returns nothing
and reports that it is blind.

The scheduled oversight observer runs independently of the Keeper service
check. Friction sources have independent deadlines and an unreadable source
adds a blind report alongside the available evidence. A missing tracking
source labels observed failures with unknown link status.
Malformed history rows count as gaps while valid run and push incidents remain
available to the friction check.

The feeder's `codex-pool-underuse` oversight finding reports a Codex window
below 70% of its observed usage pace when implementation or review work is
ready. Its evidence includes the window and the tick's admission count.

### Overdue retirement and operator work

The keeper host sends `retirement.overdue` findings to
`plangraph oversight inbox --role attended-impl --open`. Set
`PG_OVERSIGHT_DECISIONS_LOG` for an explicit table with a `By` column, or configure the
[Keeper decision source](decision-record.md) and use its full document.
`PG_ALPHA_REPO` selects the checkout whose committed `configuration/retired.toml`
and source are inspected. The check reports matches after seven UTC days and verified
operator orders with no recorded start after 48 hours. Both readers must find the same unique row and operator author.
Findings from the other source still appear if [decision reading](decision-record.md#read-decision-text) or source inspection fails.

### Keeper dumps on several hosts

The keeper host's `keeper.backup` check reads the dumps of this host and of the registry hosts
that name a Keeper dump folder; see [Keeper schema backup](keeper-backup.md#alarms).

### Managed worker checkouts

Host profiles can order build, worktree and temporary drives separately. Drive
admission checks the configured byte floors. On Linux it checks that configured
mounts are present. On Windows it checks writable fixed volumes. The profile
commands and readiness probe verify mounts before sampling free space. Both
readiness output formats report a host with drive drift as unready.
The disk hygiene profile readback uses the shipped unit's environment file
list to recognize operator overrides, including the shared hand-writer file.

Configure the work-copy library with `PLANGRAPH_WORK_COPY_DSN` and the
registered host ID in `PLANGRAPH_WORK_COPY_HOST` or `HOST_LINK_ID`. Use a
local PostgreSQL socket or protected tunnel. Disk hygiene uses registry entries,
Git publication and process inventory to decide which terminal copies it can
reap. Native review clones record completion when their owner releases them.
A review copy whose owner is gone also ends once its run record holds a finished
`pass` or `fail` verdict for that exact checkout. The reaper records the end and
removes the copy once the usual checks, the idle window among them, allow it. A
review without a stored verdict keeps its copy.
Hygiene checks both flat native run paths and project-specific run paths. A
terminal run with a stale live registry row still needs the normal idle,
ownership, publication and process checks. A clone with incomplete process
evidence stays in place.

The publication check of a clone runs Git without the caller's `GIT_*`
variables, so it reads the clone and its registered source and no other
repository.

Disposable reaper dry runs and removals both require current checkout pins,
run ownership and process inventory. If inventory exhausts the cleanup budget,
the reaper leaves the checkout in place. An unavailable registry leaves the
rest of the maintenance pass and its disk diagnostics available.

Disk hygiene records complete directory measurements in `disk-growth.json`.
It raises a growth alarm when a device gains more than 10 GiB per hour across
the measured directories. The alarm includes the five largest increases.
A malformed sample is replaced by the next complete measurement.
When a watermark scan cannot measure every root on a device, it updates the
capacity counters and keeps the last complete directory sample and its time.

Host comparison uses the larger of one-minute CPU load per core and CPU pressure
expressed as a fraction. Equal scores are ordered by load, then pressure.

### Spawnd resident memory

Linux `pg-spawnd serve` includes `rss` and `rss_over_cap` in `plangraph_agent_health`.
It writes the sample to `spawnd-rss.json` when the state directory exists. It reads VmRSS
from the serving process and binds the sample to the boot, PID and process start time. The local
`host.memory` oversight check reports a cap crossing from a fresh sample of that instance. It also [names each process killed for memory](../deploy/oom-policy.md#which-process-was-killed).

Set `PG_SPAWND_RSS_CAP_BYTES` in the service environment to the observed steady-state
byte count when it exceeds the 1,000,000,000-byte default. Set
`PG_SPAWND_RSS_RESTART=on` on the selected host to opt in. Above the cap, the daemon
closes admission only after tool calls, supervisor handles and adopted-run slot releases
settle and durable records release ownership. Surviving processes and pending Git recovery
block replacement. The daemon verifies its user service manager, saves the decision in
`spawnd-rss-restart.json` and exits for the manager to restart it. Busy or unverifiable
instances continue serving and report the reason. On the first enabled host, read back a
healthy new instance and compare it with the persisted restart decision before enabling another host.

### Host load counters

`pg-spawnd host-load` prints one reading of this computer's load counters as JSON. The
`host.load` oversight check takes such a reading from every work host of the registry each
five minutes. What it reads and when it warns is in
[Why a computer is loaded](operations/oversight-inbox.md#why-a-computer-is-loaded).

### Fleet share

`host-sync` renders a profile's `[fleet_share]` into the user's `agent.slice` and names that slice in the worker service drop-ins. `pg-package-host` does not choose a host whose share cannot take the start, and the `host.fleet_share` oversight check reads the slice back. See [the fleet's share](operations/fleet-share.md).


### Host work root

`plangraph work-root --project PROJECT --kind runs|clones|trains|review` prints
and prepares the checkout parent on the selected host work filesystem.
`plangraph land-train fold-docs` prepares its disposable checkout in the
repository's managed `trains` directory on hosts with a configured work root.
`--outside DIRECTORY...` lists Git work copies outside the configured roots.
It exits 1 when it finds a copy and 2 when the scan cannot complete.

A new native writer or batch-steps run gets its checkout at
`<work root>/<project>/runs/<run id>`, and an agy review copy goes under
`<work root>/<project>/review/`. The project is the name of the repository's
origin. A host that names work drives never falls back to the run folder or the
temporary folder: when no drive can take the copy, the run is refused with
`disk_low`. A host that names no work drive keeps the writer checkout in the
run folder and the review copy in the temporary folder. On WSL, [work drive selection](operations/writer-work-drive-backing.md) checks both the guest mount and its backing volume.

The feeder and native starts use the same drive chooser. It applies the configured
drive order to the eligible mounts. With no outstanding reservations, the start
needs the smaller of 60 GB and 15 percent of the drive. Configured floors and room
reserved for unbuilt writers also apply. A feeder question reads the chosen mount's
free space without advancing the round-robin cursor. Native starts prepare the
checkout parent on the selected mount without choosing another drive.

Host-run uses `plangraph work-root --attach REPO PATH REV` and
`--detach REPO PATH` for temporary linked checkouts. The commands use the
repository mutation lock and update the work-copy registry when configured.
`--copies` lists registered work copies, `--usage` reports measured bytes and
copy counts by host and project, and `--reconcile` updates the current host's
rows against its configured roots.

On native Windows, configure fixed drive roots such as `D:/` and prepare
`plangraph/worktrees` on each eligible drive. The resolver verifies that the
drive is writable and prints a path in the native spelling that Git accepts.

## Worker environment from host profiles

`host-sync run` applies the registered local profile during rollout.
`plangraph host-sync --install-host-profile PROFILE` applies a specific file.
The generated environment carries the ordered build and worktree mount lists,
the drive policies, and the configured writer cap. An eligible build drive
also supplies the default Cargo target. Host sync preserves other assignments
and verifies the environment of any active service it restarts.
An assignment in an environment file that a shipped unit reads, including
`hand-writer-reaper.env` for `pg-disk-hygiene.service` and
`pg-spawnd-serve.service`, overrides the profile default.
An unreadable or malformed hand-writer settings file stops disk hygiene and skips hand-writer cleanup in host-sync.
Host-sync checks verified inactive run caches and publishes the settings fault in its cache receipt.
The pressure sampler measures explicitly configured roots and reports the settings error.

A line the operator wrote in `plangraph.env` wins over the profile: the generated
block leaves out its key, so no key stands twice. Before the installer replaces
the file it reads the new text with the program's own reader. A text the reader
refuses leaves the old file in place, and the message names the line number and
the key, never the value. `host-profile drift` reports a `plangraph.env` that the
reader refuses, as a finding of its own with the refusal text.

Worktree drive admission reads `PLANGRAPH_WORKTREE_MOUNTS`,
`PLANGRAPH_WORKTREE_DRIVE_POLICY`, `PLANGRAPH_WORKTREE_MOUNT_SELECTION` and
`PLANGRAPH_DISK_MIN_FREE_PERCENT`. The agent inventory's unit and an SSH
session do not carry them. A collector with none of them reads these names, and
no other, from `systemctl --user show-environment`.

A new start has its own demand in free bytes, and an unset percentage asks for no
more than 60 GB: [free disk for a new start](writer-feeder.md#free-disk-for-a-new-start).
The oversight checks of the feeder and of writer places read a former computer
name as its registry id ([computer names](writer-feeder.md#one-name-per-computer)).

`plangraph host-profile drift PROFILE` checks the generated files, active
services, and drive floors. A missing WSL mount finding names its logon task.
Host sync records these findings in the oversight inbox so each distinct drift
can be tracked until the profile recovers.
The native Codex readiness commit probe creates its source and linked checkout
under the managed project runs directory when the host has a configured work root.

## Host release activation

Host sync checks deployment roles and site inputs before advancing the checkout
or publishing binaries. An unresolved role refuses installation. Set
`PG_HOST_ROLES`, write `host-roles`, or set the local registry entry's
`env.PG_HOST_ROLES` when the role cannot be resolved. A family with missing site
inputs waits for them while the rest of the release installs. The receipt names
the missing inputs per family and records
`owner_hold` for held timers. Use `host-sync --check-release REPO HEAD` to read
the unit dispositions.
The scheduled cycle verifies an installed and receipted release before running
candidate preflight. A marker release restores timer enablement suspended by host
sync, and a mask prevents writes to the entire family.

The timer uses the default `host-sync.json` policy. Each follower waits for
the configured canary's healthy receipt for the exact candidate revision.
The candidate CLI owns activation planning and same-cycle readback. Later
readback verifies the installed candidate executable against the release
receipt before asking it to verify units and hooks. A docs-only revision can
reuse that receipt when the release inputs still match. Candidate rollback
uses the last saved installation progress if the primary journal is damaged.

A candidate install compiles everything before the rollout snapshot. One build
holds the marked host binaries and the Claude hook programs that the candidate's
settings register; the receipt lists both, and activation only publishes. A
build-host receipt without a hook program gets it built in the same stage. The
candidate CLI refuses a staged set that lacks a registered hook program, names
it and changes no file. A hook whose binary name a release mark gives to another
package is refused the same way, naming both packages: a receipt records names
only. These marks are those of the workspace members that `rust/Cargo.toml` lists
at the release commit, each written as a folder name: a pattern such as `*` in
its members or exclude list is refused, as is a member without a manifest, and a
folder that is no member is not read. Each registered hook program also carries a
`host-binaries` mark, so a controller installed earlier stages it too. A
controller that cannot read a newer candidate's hook settings prints `WARN` and
leaves that check to the candidate CLI.

One released binary is `fleet-msg`: it runs the fleet bus client that sends [urgent
lines](operations/oversight-inbox.md), from any folder. A release prints the path of a client that is missing.
`fleet-msg --version` alone is answered by the released program itself, so the health probe needs no checkout.

Each call of the candidate CLI has a time budget: 540 seconds for activation, 120 seconds for planning, readback and
owner lookup. A call that runs out of time names the step, the budget and, on Linux, the last child command seen under
the candidate CLI.

Release recovery and failure observations wait up to ten seconds for inbox
contention. A timeout leaves the previous findings intact and reports the inbox
error alongside the original release outcome.

See the [host release runbook](../deploy/systemd/README.md#host-release-binaries); a host with `build = "receive"` installs [ready-built programs](../deploy/systemd/README.md#ready-built-programs).

On Unix, the released `plangraph` binary includes `plangraph owner serve`, built with `hyper`,
`hyper-util` and `http-body-util`; see [owner web](owner-web.md).

### WSL interop warnings

On WSL, host-sync and the `host.wsl-interop` oversight check name the computer,
the state of `WSLInterop` and the [root setup command](setup-components.md#wsl-executable-interop)
in one warning. Host-sync continues its normal checks.

## Writer PostgreSQL test readiness

The worker-only fixture uses PostgreSQL 16 server tools and the test checkout's
Python and psycopg. CI stages the CLI for the owner-web fixture with
`web-save-proof`. In the Plangraph checkout, run
`plangraph host-sync --install-env writer-test-postgres` as the writer account
after the site package provisioner installs the tools. The manifest then
activates `plangraph-writer-test-postgres.service`.

Run `pg-host-readiness --project PATH --registry FILE --state DIR --json` on
the actual writer host. Use the current Plangraph checkout for `PATH`, the
registry at `~/.config/plangraph/hosts.json` for `FILE`, and the state directory
at `~/.local/state/plangraph` for `DIR`. The `postgres_test_fixture` field
contains a fixed category such as `present`, `missing_tools`, or `connection_failed`. Fixture
availability is independent of general host readiness and does not affect the
JSON `ok` field. The registry binds the
observation to its `self` host. If the periodic sampler publishes only legacy
fields, rerun this command on the destination immediately before ranking
fixture-required work.

For provisioning from another directory, pass `--project PATH` to
`host-sync --install-env writer-test-postgres`. Deployment passes the selected
checkout so provisioning can use its test interpreter. An explicit `PG_BIN`
must identify a complete PostgreSQL 16 tool directory.

## Branch cleanup credentials

`plangraph lane-cleanup --apply` signs the land App's token itself, so a host needs no separate
GitHub tool for it: the site config's `land_app.issuer` and the App's private key file (mode 0600,
`land_app.key_file`). The dry run needs neither. Setup and refusals: [lane lifetime](lane-lifetime.md#the-land-app-token).

## Settings files and pages

- `plangraph settings-export` writes the settings in force; see [the page Settings](settings-page.md).
- Controller host sync refreshes the hourly collector and weekly report settings
  after publishing the release binaries. The preview names settings files it
  would prepare, including during a candidate rollout. The five-numbers family
  reports quota availability separately. During a forge outage, both telemetry
  environment installers fill independent defaults and report a missing
  `PLANGRAPH_THROUGHPUT_REPO` on stderr. Settings file I/O failures roll back the release, including its
  [telemetry settings](throughput-telemetry.md).
- `plangraph-cli` checks a web address of the [owner web settings](owner-web.md#configuration) with the
  `url` crate, by the rules that a browser applies to it.
