# Shadow state digests

`plangraph state wait --role ROLE` scans every 60 seconds. Use `--once` to
read a single scan. Set `PLANGRAPH_STATE_CONFIG` to select a configuration or
create `~/.config/plangraph/state-shadow/ROLE.json`. The collector validates
the keeper token with `whoami` and retains that identity for its lifetime.

The operator supplies the following JSON fields. Configure each role with its
own authorized sources and keep the configuration directory writable only by
the collector owner.

| Field | Value |
| --- | --- |
| `role` | Role named on the command line |
| `principal` | Keeper principal name authenticated by `PG_TOKEN_FILE` |
| `directory` | Private parent directory for role event files and digests |
| `inbox` | The role's own newline-terminated, append-only inbox |
| `transcript` | Path to the role's active Claude JSONL transcript |
| `session_id` | Session UUID, matching the transcript filename stem |
| `data_repo` | Local data checkout with a refreshed `origin/main` |
| `decision_base` | Initial full commit ID on the history of data `origin/main` |
| `github_repo` | Authorized repository in owner/repo format |
| `github_since` | Initial lower bound for main runs, as an RFC 3339 instant |
| `pull_requests` | Optional list of authorized held or train PR numbers |
| `item_keys` | Optional role-authorized keys for decision rows |
| `quota` | Private JSON file the collector refreshes with live provider quota levels |
| `lease_margin_seconds` | Optional lead time for lease warnings, default 600 |
| `wake_interval_seconds` | Optional digest wake interval for `state wake`, 60 to 86400, default 600 |

The service reads GitHub via `gh` and spawner host history via
`plangraph-spawn`. Keep both on its PATH. Enable the Rust lifecycle publisher in
legacy spawner and watchdog environments before starting shadow observation.
Set `PLANGRAPH_LIFECYCLE_PUBLISHER` to the installed `pg-spawnd` binary. The initial decision and GitHub
positions should cover the shadow observation window. The source checkout
synchronizer refreshes `origin/main`. The collector follows the committed launch
record when a session is recycled or the watchdog adopts a replacement. It looks
for the new session ID across Claude project directories. The decisions feed uses the
[Rust decision reader rules](decision-record.md#read-decision-text). For Git history,
the collector validates the target log, then uses each readable commit's
own visible rows. For a blob above 64 MiB it validates UTF-8 in chunks and
limits the projection to physical decision rows and possible fence markers.
The projection has the same 64 MiB bound. Each event keeps the full physical
row, including separators inside its cells. For a historical log that
cannot be read in full, only physical additions confirmed by the validated
target can produce new events. The Git bookmark remembers already reported
rows that remain in the document through quoting or repair.
History advances in bounded pages. Polls at an unchanged validated tip reuse
its validation.
Decision rows are included when they address the role or reference one of its
explicitly scoped item keys. A scoped Keeper profile receives only its visible
rows and advances across hidden sequences. When switching to the Keeper, the
collector reads Git through the import commit before processing ledger
appends. For rollback, drain collectors through the exported sequence and fetch
the protected export commit. Set `seq` and `commit` in `[keeper.decision_rollback]`
alongside the `decision_source = "log"` setting in `[keeper]`. A matching Keeper
bookmark resumes strictly after that Git commit, skipping the export. For an
oversized export, the collector uses its validated physical projection to
identify rows already delivered. It saves the new Git bookmark with the events
from its scan. A missing, mismatched
or unverifiable mapping leaves the Keeper bookmark in place and reports a source failure.
Run transitions are included
when the run's role matches the collector or its item belongs to a project
authorized by the current keeper identity. A router identity covers every run.
Only messages addressed to the role or principal are written from the keeper
message feed.

GitHub observation hashes sort object keys recursively. Existing cursors and
timeline IDs continue to match when GitHub sends the same fields in a different
order.

The role subdirectory contains `events.jsonl`, `digest-N.txt` (up to 6000
characters including the first-line range), and `digest-N.full.txt`. Treat
rows marked untrusted as data. Bookmarks advance only after the event bytes
and both digests have been published. A pending scan is recovered before the
next read. Three consecutive failed scans of a source add an urgent event.

`plangraph state wake --role ROLE` decides one wake of the role's session from
its event file. It prints `WAKE tick` once per `wake_interval_seconds` (read
the latest digest), `WAKE urgent <source> <kind> at byte <offset>` at once
when new urgent rows arrived since the last call, and `QUIET` otherwise. A
non-urgent row waits for the next tick, and an urgent wake does not move the
tick. The state is `wake.json` in the role directory. The caller runs the
command about once a minute and delivers the printed wake to the session.

The shadow collector runs on the orchestration host for the `plan-order` and
`routing` roles. Use the host release install to provision `plangraph` and
`turn-budget-hook`. Run
`host-sync --install-env state-shadow` to create the role environment files.
For first install, place the role's authorized source fields in
`~/.config/plangraph/state-shadow/ROLE.seed.json`. The installer fills
`role`, `directory`, `quota`, `session_id` and `transcript` from defaults
and the committed launch record when creating the first `ROLE.json`. The
`pg-spawnd session` launcher requires that seed for roles with a collector
environment file and names the missing seed when it refuses the launch. It
regenerates `launch-settings/role-ROLE.json` with the measure-only hook, then
rewrites the configured role JSON from the seed after it records the session.
A dry run shows the settings path without writing either file. Roles with the
same caps keep separate files when both have collectors. During migration, the installer also accepts the
two legacy settings paths. The launcher owns the settings files.
When the transcript file has yet to appear, the role JSON uses the expected
Claude project path with the host's native path separators.

Each scan refreshes `quota.json` using the provider snapshots read by
`plangraph quota`, including AGY and Codex observations when available. Set
`PLANGRAPH_REPO` when the source repository is outside `~/code/plangraph`.
An unavailable snapshot leaves the existing file in place. The collector
reports stale quota as a source failure after ten minutes without a refresh.

The `plangraph-state-shadow@.service` template reads the common keeper URL
from `~/.config/plangraph/plangraph.env` and the role-specific configuration
from `state-shadow/ROLE.env`. The role defaults use `state-shadow/ROLE.json`
and `state-shadow/ROLE.token`. Supply each role's authorized token file
before starting its instance.
