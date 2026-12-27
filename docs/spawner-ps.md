# Cross-host ps

`plangraph-spawn ps` and MCP `plangraph_agent_ps` read the same fleet view.
`--all-hosts` is an alias for the default. `--local` reads this host's stored
records and `--active` omits terminal local history. Without site configuration,
the listing can still report local records. An optional
`$XDG_CONFIG_HOME/plangraph/ps-hosts.json` (default: `~/.config/plangraph/ps-hosts.json`)
supplies `{"hosts": [{"name": "display-label", "target": "ssh-alias"}]}`.
Keep this file private and outside the repository. Names are public display
labels; targets and transport stderr never appear in replies.
The installed view uses the bounded `runs --changed-since` transport. Each
owner needs `pg-spawnd` available to its SSH shell.

The local listing skips unreadable records. Native batch admission requires a
readable ownership inventory and refuses if a run record or its relevant
private launch request is malformed. The writer-place count of `agents-view` reads
every record but parses only open ones in full (`running` or `waiting`, no `ended`),
several files at once. Admission's own count reads each record in full.

A writer start also counts the builds that other writers on this computer have still
to make. A run record that cannot be read refuses the start as `disk_low`, because it may be a
writer's. Of two starts at once, the one that started earlier does not count the later one.

The explicit Python compatibility collector needs `python3` and plangraph
available to the SSH shell on each POSIX host.
Windows entries use `win_src`, for example `C:/source space/plangraph/src`;
the command normalizes path separators for cmd.exe, groups the source guard
so an existing directory reaches Python, and runs
`python -m plangraph.spawner.remote_ps` with that PYTHONPATH.
A host's checkout path and optional `state_dir` come from `pg-spawnd genconfig sources-or-empty`,
which indexes `hosts.json` by ID, alias and SSH target. If the projection is unavailable,
the configured path stays in use. The query sets `PLANGRAPH_SPAWN_STATE` to the selected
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

The shared roster merger gives the owning host's observation priority when
several rows carry the same run ID. The mirror can supply missing batch
metadata. Process and host measurements come from the owning observation.

## Owner projection

The owner journal carries private chain receipts with the run projection.
Receiver writes require a dispatcher receipt bound to the host that supplied
the page. A fetched receipt may advance a prior copy from the same owner.
Locally owned receipts retain their ownership and contents.
Batch review serving provenance travels inside the writer's vote with each seat
identified by its run ID.

The dispatcher stores the latest owner metadata and the last contiguous cursor
for each host in `run-lifecycle/owner-projection.json`. A successful read can
advance this cursor only with a complete page. A failed or discontinuous page
keeps its last bookmark, and a later read tries again. Remote origin receipts
remain visible as `unknown` with `owner_freshness: quarantined` until the owner
answers for the run. A verified terminal owner row removes the active entry.
The same refresh supplies installed `wait`, `status` and metadata `result`, as
well as MCP status and bounded spawn waits. Concurrent readers retry the short
publication lock within the query budget. A live observation from the same
generation leaves a settled dispatcher receipt intact. For legacy receipts,
an owner start after the recorded end can establish a resumed round. A
dispatcher cancellation remains visible during an owner outage. Wait and
active PS recognize ended runs with legacy terminal status names.

Before a configured RSS replacement, the daemon checks local ownership records
with admission closed. Any unsettled or unreadable record defers the restart.
The check reads the saved records without reconciling or rewriting them.

PS and writer admission reconcile the records they list: a run whose supervisor
has exited is ended on disk. The agent inventory only reads them for its writer
places. It leaves such a run out of the count and its record as it is.

Standalone affected tests and check runs remain visible in PS. They contribute
no unbuilt-writer disk reservation to the next writer's admission.

### B16 bundle replay

Replay an extracted bundle with the daemon from the release under test.

```sh
PLANGRAPH_B16_BUNDLE=./bundle pg-spawnd replay-b16 b16.tsv
```

The command joins `owner/runs/<run-id>/record.json` and
`dispatcher/<run-id>/record.json` by run ID. The bundle's `runs.tsv` is an
inventory. The paired record files determine which runs are replayed.
Replay publishes the captured owner records into a temporary journal, then
applies its pages to the captured dispatcher receipts with the dispatcher
projection. It uses no live state or network transport.

The report has one row per pair in run ID order, with `run_id`, `owner_state`
and `dispatcher_state` columns. The command prints the terminal and still
running counts. An unset or empty `PLANGRAPH_B16_BUNDLE` skips the replay
without writing the report.
