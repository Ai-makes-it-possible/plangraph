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

A replay receipt can point to a native run that only its target has recorded. A wait binds that continuation to the parent receipt’s target and uses the same owner projection.
When the final launch reply is lost, `ps` shows the relay's send time until the
origin receives the target's run record. Owner projection accepts the target's
start time even if its clock is behind the relay's. A failed clock probe leaves
the dispatcher free to try the next host or settle the request locally.

The serving daemon advances each host's cursor in
`run-lifecycle/owner-projection.json`. A contiguous page can contain malformed
rows. The daemon skips those rows and alarms with their sequence numbers.
Imported batch admissions retain the run binding on claims acquired by the launcher.
A discontinuous page keeps its previous cursor. A final page, including an
empty one, records the host's current watermark. Top-level adapter failures
carry their reported reason in PS and the daemon log.
Installed queries and MCP read this projection while the daemon owns it.
An immediate result can show `unknown` until the daemon publishes a valid page.
A standalone query uses its own cursor within a 15-second ceiling. The daemon
waits for the polling lock, then leaves 5 seconds between rounds with an open
run and 25 seconds when its records and projection are idle. An in-process
wait for an unsettled run wakes the daemon poller immediately.
Origin receipts remain quarantined while awaiting valid owner evidence.
For native writers and explicitly bound overflow receipts, the result reader
and daemon fetch the full receipt before saving its end, including review
output, served family and fetch instructions. Older dispatcher rows with
only an overflow flag use terminal metadata from the validated owner page.
Saved ends survive outages and a later round can replace one with a newer
owner start.
Dispatcher cancellations keep priority. Wait and active PS recognize legacy exits.
The journal records a supervisor ownership transfer and advances its watermark before the supervisor confirms a detached start. An explicit start rechecks its monotonic cutoff after publication.
The daemon also imports chain files from the bound writer host and retains
locally written queue and outcome files. A failed import keeps the daemon at the
same page for the next poll. A changed chain receipt advances the owner journal
even if the run status is unchanged.
The controller reads compact votes with a roster digest and original votes with
an explicit roster. The 4 KiB compact wire limit excludes imported provenance.

Keeper checks origin-owned runs in the configured repository during apply.
Under the chain lock, `chain/install.json` checks the full selected local queue
receipt and the install receipt's run, batch, repository and item revisions.
Proof requires a merged selection. Changed selections and imported install
receipts refuse publication. A changed receipt advances the attempt by one.
Each write is atomic and leaves its lifecycle notification pending.

The lifecycle transport currently carries install receipts under writer
ownership. Keeper keeps [installation watches](keeper/merged-close.md#installation-watches)
pending until it has authoritative landing and controller-owned transport.

A sealed [feeder trial pick](writer-feeder.md#trial-picks) is a local selection
record. The feeder shows it through `feed --once --readback`.
The sealed pick record has a test-only fixture that pins the order of the preclaims and the revisions granted at admission, as described in [Pick receipt](spawner/PICK-RECEIPT-A2.md); it adds nothing to the PS output.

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

pg-spawnd record-publish ends within one 8 s deadline, below the caller's 10 s limit: the wait for the run journal, its retries and the following vote update (including the cleanup of a waiting review) share it, and the cancellation projection of a record that is not native waits for its lock no longer than that deadline.
