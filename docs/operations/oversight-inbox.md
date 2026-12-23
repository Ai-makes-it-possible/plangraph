# Oversight inbox

The `pg-oversight.timer` user unit runs `plangraph oversight run --due` each
minute. The host's role determines which checks run. Each check follows its cadence in
`rust/plangraph-cli/src/oversight/checks.toml`. The runner updates
`heartbeat.json` and appends check results to `runs.jsonl` under
`~/.local/state/plangraph/oversight/`.
The user service allows up to 90 seconds for each invocation. The oversight
CLI tests launch the Cargo-built binary in a temporary home with an isolated
environment.

Oversight resolves deploy roles from `PG_HOST_ROLES`, then `host-roles`, then
the local entry in `hosts.json`. Both files are under
`${XDG_CONFIG_HOME:-$HOME/.config}/plangraph`, which also supplies the remote
inventory. A malformed registry or invalid role found during role resolution
refuses the run before updating its heartbeat.

The service uses the standard checkout under `~/code/plangraph` for Git-backed
checks. Set the service working directory for installations with another
checkout location.

Run `plangraph oversight inbox --role overseer --hosts all --actionable`
at the start of the oversight beat. The command reports an unreachable
runner as stale and keeps its last available findings. Omit `--hosts all`
for the local inbox. Run `plangraph oversight collect` to refresh the
overseer's remote snapshots without displaying the findings.
WSL entries use the registered distribution and guest PATH for both collection
and acknowledgement. A fresh report remains visible if its cache cannot be
written. On a cache miss the acknowledgement command looks up the finding
in the live inboxes.

Use `plangraph oversight ack ID --item KEY` to link a finding to the item
tracking its fix. An acknowledged finding leaves the actionable view.
The full inbox retains it and continues to record whether the signal
persists or recovers. After recovery, use
`plangraph oversight ack ID --fix SHA` to record the fix commit.

To inspect one signal, run `plangraph oversight run --check ID`.
Urgent transitions notify the configured recipient roles through
`fleet-msg`. Delivery failures appear in the runner journal and the
finding remains readable from the inbox.

## Feeder shadow

On each attended pass, read `plangraph oversight run --check feeder.shadow`
and `plangraph oversight inbox --hosts all`. The comparison reports recent
failed evaluations, missing hosts, idle places, and feeder writers without a
permitted start.
The all-host view reads latest comparison evidence for local and remote
scheduled hosts even when the inbox has no findings. Missing or stale
comparisons are shown for each scheduled host. A live feeder-origin writer whose
status file is not on a start row of `feeder/starts.jsonl` raises an urgent
finding even if it started before the comparison window. A
`pg-feeder.timer` that has been active for ten minutes without a shadow record in
the last ten is its own finding, for example after a local override drops
`--record-shadow`. While the timer's state cannot be read, or it has only just
started, that finding neither opens nor clears. A start record that cannot be
read is a coverage gap: it raises no live feeder alarm and lists no live feeder
run, and placements are still compared. A launch that the spawner still holds in
its queue is not compared.
The coverage gap, placement disagreement, live feeder alarm and missing record
have independent keys so each can clear on its own evidence. A healthy comparison
does not open a finding. For machine collection on one host, use
`plangraph oversight inbox --json --coverage`. An available checkpoint follows
the findings array as a `FEEDER-SHADOW` line.

`bus.unanswered` tracks individual and grouped asks until Keeper records an
acknowledgement or a linked reply reaches the sender. For signed replies the
check resolves role names through the fleet bus inventory when configured.
An unavailable forge comparison keeps the ready-head observation incomplete.
Confirmed observations of other heads remain available.

Run `plangraph oversight baseline --accept` to accept the current failed
system and user units on this host. The command replaces the stored
baseline after both managers answer successfully. New failures outside
that baseline produce `units.failed` findings.

The Keeper liveness check reads `GET /v1/health`. The endpoint publishes
`status` and may supply `claim_preflight_s` for claim clients. A successful
`status: ok` clears the reachability streak. When the response supplies an
applied `schema_version`, the check compares it with the schema compiled
into the CLI.
