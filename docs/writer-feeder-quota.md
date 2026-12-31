# Writer feeder quota observations

## Native Codex quota observations

Native Codex writers record their rate limit in `~/.codex/sessions` (the `.jsonl` files at the root
and under year/month/day). On each writer host `plangraph quota native-observe --account ALIAS`
prints the row the newest `codex` event would add:

```json
{"rows":[{"provider":"codex","connection_id":"ALIAS","window_key":"weekly","remaining_percentage":75.0,"next_reset_at":1900000000,"created_at":"2027-01-15T08:00:00Z"}]}
```

Only the event time and the used percent, window and reset time of the primary window are read.
`ALIAS` is the opaque account name the deployment owner assigns; hosts that share a subscription
share it, and it equals the gateway's connection id only when both are verified to be one account.
No row and a named reason (`no_session_source`, `no_codex_observation`, `malformed_record`,
`invalid_timestamp`, `invalid_reading`, `future_observation`, `ambiguous_observation`,
`scan_incomplete`) come back, with exit status 1, when there is no usable newest event.

Both commands are report-only until `PLANGRAPH_NATIVE_QUOTA_WRITE=1` is set on that host. With the
switch, `native-observe` needs `--account` and `--out FILE`, and the file receives this run's rows
(an empty list after a failed scan), mode 0600; without both it writes nothing and exits 2. The
center adds those files to its envelope:

```text
plangraph quota native-merge --envelope DB.json --native ALIAS=FILE [--observation-limits SMALLEST:LARGEST] [--out FILE]
```

A file with a foreign field, account or value contributes nothing. The newest row of an account
and window wins over the stored one. With `--observation-limits` (the smallest and largest
`quota_max_age_seconds` of the receiving workers, at most 21600), a native row no older than the
smallest limit also drops the same account's other stored windows that are older than the largest
one; native rows are never dropped. Without it they stay, and the reader refuses that account. To roll a host back, unset its switch and
remove its `--native` input. Copying the files from the writer hosts to the center is not part of
these commands.

## Native Claude quota observations

`plangraph quota native-observe --provider claude [--account ALIAS] [--out FILE]` runs
`claude -p "/usage" --output-format json` (no model call, no cost; `PLANGRAPH_CLAUDE_BIN` names another
command) and prints the rows of the lines `Current session: N% used · resets WHEN (UTC)` (window `5h`)
and `Current week (all models): N% used · resets WHEN (UTC)` (window `weekly`). Model weeks and the rest
of the report are never read, stored or logged. `WHEN` is `Jan 7, 2027, 11am`, `Jan 7, 11am` or `11am`
(a time already passed means the next such time); any other zone than UTC, a missing, repeated or
malformed line, or a reset in the past gives no row for that window: unknown, never 0 percent. The command
may run for 60 seconds. With `PLANGRAPH_NATIVE_QUOTA_WRITE=1`, `--account` and `--out`, the file is written
like the Codex file, and a file younger than 10 minutes is kept without asking Claude Code again.
`native-merge` and `--native ALIAS=FILE` take the `claude` rows beside the `codex` rows of the account.
`--export` and `--push` take `--claude ALIAS=FILE`, which with the switch on runs this observation into FILE
and merges it; the shipped `pg-quota-facts@.service` passes it, so no further script is needed.

## Publishing the quota snapshot

`plangraph quota --export PATH` writes the center's envelope and `plangraph quota --push
SSH_DESTINATION` replaces a worker's `~/.config/plangraph/quota-facts.json` over SSH. Both read the
quota snapshot store, stamp `observed_at` with the export time and keep the observation times. They
take the `--native` and `--observation-limits` inputs above. A snapshot without a usable codex
observation is not published, and a cut transfer leaves the previous file. The publisher applies no
age limit: an old observation arrives unchanged and the worker refuses it as `quota_stale`.

`pg-quota-facts@.timer` (one instance per worker) pushes every five minutes to the `HOST_LINK_SSH` destination of
`host-links/WORKER.env`. Set `QUOTA_SNAPSHOT_DB` in `quota-alarms.env`, and extra arguments as
`QUOTA_PUSH_ARGS`. The native rows are published only when one of those two files also sets
`PLANGRAPH_NATIVE_QUOTA_WRITE=1`; without it the push reports them and sends the store rows alone.
Host sync installs the template and enables no instance; enable one when the
feeder leaves dry mode, after the site's earlier push timer is stopped.

