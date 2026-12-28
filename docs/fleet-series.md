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

## Deliver readiness reports

The keeper's `host-ready.service` runs one readiness sweep, then calls
`pg-fleet-series deliver-readiness SWEEP.json` with that sweep's completed reports.
For each remote host it sends the matching keeper report over the registry's SSH
route, including the WSL hop where configured. The receiver stores the report at
`~/.local/state/plangraph/host-ready/<host>.json` using an atomic replacement with
mode `0600`. It keeps the original `checked_at` and skips reports whose timestamps
are equal to or older than the local copy. The keeper is already covered by the sweep.

Placement on a worker requires that worker's local report to pass the freshness and
verdict checks. The collector can still use the keeper's evidence for its peers.
Delivery also carries FAIL reports so placement can refuse on the latest verdict.
The service journal shows `HOST-READY-DELIVERY-OK` or `HOST-READY-DELIVERY-FAILED`
with the destination. A delivery failure leaves that host's report and the keeper's
record in place while the other transfers proceed.
