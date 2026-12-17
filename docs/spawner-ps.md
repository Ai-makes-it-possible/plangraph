# Cross-host ps

Run `pg-spawnd ps` to list the configured fleet. Use `pg-spawnd ps --local` for
the current host or `--state PATH` to select a different local state directory.
The listing and feeder count a mirrored run once by run ID. When the owning
host returns the run, its current status wins and the receipt can supply
missing batch membership. A host error still has its own diagnostic row.
The package probe can use the same local PID evidence for a run awaiting
input. Reconciliation by `ps` still applies to records marked `running`.

The Rust fleet listing uses the existing Python transport collector to query
hosts. Without site configuration, ps retains its local-only behavior. An optional
`$XDG_CONFIG_HOME/plangraph/ps-hosts.json` (default: `~/.config/plangraph/ps-hosts.json`)
supplies `{"hosts": [{"name": "display-label", "target": "ssh-alias"}]}`.
Keep this file private and outside the repository. Names are public display
labels; targets and transport stderr never appear in replies.
Each POSIX host needs `python3` and plangraph available to its SSH shell.
Windows entries use `win_src`, for example `C:/source space/plangraph/src`;
the command normalizes path separators for cmd.exe, groups the source guard
so an existing directory reaches Python, and runs
`python -m plangraph.spawner.remote_ps` with that PYTHONPATH.
A host's checkout path and optional `state_dir` come from the host registry when it has one
(`hosts.json`, matched by id, alias or SSH target); the query runs with `PLANGRAPH_SPAWN_STATE` set to
`state_dir`, so runs launched into a nondefault state directory are listed.
Queries run concurrently with a three-second subprocess timeout (nine seconds for a WSL or Windows host) and no interactive
authentication or retries. The remote endpoint reads only local records, preventing
recursive fan-out. Only live remote records are included, labeled with the
configured host name. Failures yield a named `unknown` row with the fixed reason
`host query failed`, `host src missing` (exit 44), or `host unreachable` (exit 255).
Transport failures additionally expose a bounded `error` field containing only a
recognized exception class and SSH exit code, such as `HostQueryError (SSH exit 1)`.
Exception messages and stderr remain private, including missing-module diagnostics;
stderr size cannot invalidate a successful response. MCP preserves the structured
error and never truncates unknown rows as ended-run history.
Doctor checks each entry with `src` or `win_src` in parallel, reporting `ok`,
`src missing`, or `unreachable`, with a three-second timeout per host.
An empty XDG setting uses the default config location. Invalid entries produce
an `invalid-config` unknown row without suppressing valid entries. An unreadable,
malformed, or incorrectly shaped configuration file produces one `invalid-config`
unknown row with reason `host query failed`, preserving the local listing without
exposing configuration contents. A missing file or an empty hosts list remains
local-only. Fan-out uses at most 16 workers; stdout is capped at 1 MiB and stderr
is discarded. MCP performs the fan-out off the event loop. Only unknown rows
expose reasons.

On Linux, the Rust MCP `plangraph_agent_ps` and `pg-spawnd record-recover`
settle local running records whose recorded supervisor and child are gone.
They check process start times for reused PIDs and preserve records owned by
scope recovery or a remote host. Settlement publishes `stalled` with reason
`dead_pid` and an end time through the lifecycle journal. Before settlement,
`plangraph_agent_status` with a run ID shows the same dead run as `exited`
with reason `pid_gone`.
Local native writer admission uses the same process evidence to count free
places. The count leaves lifecycle settlement to the record owner or reaper.

Owner-local cancellation on Linux checks the recorded writer and its
descendants, including children that started their own process group,
before reporting `cancelled`.

The Rust MCP service uses the bounded CLI fleet query when the ps inventory
exists. Its local records remain available if the fleet query fails entirely,
along with an unknown row for the failed query.
With no ps inventory, MCP ps reconciles and lists the local records.
