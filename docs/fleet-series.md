# Fleet series history

`pg-fleet-series sample` runs once a minute on each worker and publishes its
single local probe at `fleet/local.json` in its registry state directory.
Peers read that file through the registry's existing SSH route and WSL hop,
with a six-second bound per remote read. An unreadable host gets an outage row.

The collector atomically replaces private `<state>/fleet/<host>.ndjson` under
the host lock. It retains up to 1,440 minute rows and 4 MiB per host. Readers
seek to that bounded tail. Oversized new samples leave history intact.
Lost sessions require adjacent reachable samples with an increasing OOM counter.
Terminal runs get a host-specific `oom_kill_delta` when both ends are covered.
The same observations feed the [placement request](feeder-decision-evidence.md#placement-report).
An explicit probe for a local-only legacy seat registry can resolve the local run
inventory even when its closed peers lack complete route metadata.
The probe carries I/O pressure, the installed release contract, and activation state. The chooser
combines that evidence with the readiness report and records commit lag per host.
The minute request remains available when the live readiness sweep expires.
Host-sync installs the timer on hosts with the `worker` or `wsl` deployment role.
Its rollout probe uses `pg-fleet-series --version`, which prints the binary name
and version without reading or writing host state.
Check that `systemctl --user is-active pg-fleet-series.timer` succeeds and that
the newest row in this host's history is reachable and at most 120 seconds old.

Each host has a fixed timer delay of up to ten seconds to spread peer reads.
The collector reports a damaged or locked history and still publishes the
remaining histories and placement request. The collector resolves run host aliases,
DNS names and former names like the feeder. Legacy records without a host belong
to the local inventory. The writer count uses the native admission cap's record
rule. Unreadable records close writer placement and identify the affected record
while the physical probe and counts from readable records remain available.

The local collector reuses the minute snapshot and derives swap-in pressure from two fresh counter readings. An unavailable or stale reading cannot supply a rate.

## Live placement sweep

The keeper's `host-ready.timer` starts 30 seconds after boot and 60 seconds
after the previous sweep ends. After every readiness sweep, including one
that exits 1 for an unready host, `pg-spawnd place --refresh` publishes
`placement/readings.json` plus `implement-live.json`, `review.json` and
`research.json` in `placement-shadow/`. Systemd reports the readiness exit
status. The same stop hook also resamples on explicit unit stops. The sweep
excludes inventory-only hosts.

`placement.readings` raises an urgent finding after ten minutes without a
fresh sweep or three unknown readings in a row for a host. It warns about
incomplete measurements among a start's eligible candidates and reports the
last day's admissions by host.
