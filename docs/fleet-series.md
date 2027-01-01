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
Host-sync installs the timer on hosts with the `worker`, `wsl` or `keeper` deployment role.
On the keeper it reads the workers of its registry, which lists them all, so the feeder and the
spawner there compare every worker; it writes nothing on them. A worker that does not answer
gets an outage row and never holds up the others. A worker's reading may carry any alias its
registry entry lists.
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

## Published observation evidence

The minute snapshot records `state_disk_free_bytes` when the filesystem probe for
`fleet/local.json` succeeds. The same probe supplies the history row's disk-used
percentage. The placement request carries these measured bytes when the host
observation is current and readiness succeeds. Its work and Cargo headroom
still comes from the host-ready report for those roles. Older snapshots and
unavailable disk measurements carry no state filesystem size.

A readiness refusal retains its original reason and leaves disk headroom absent.
The collector rechecks [readiness freshness](fleet-readiness-return-route.md#placement-request-freshness)
after the history writes and before replacing the placement request. A failed
filesystem probe leaves the byte and percentage readings absent while the
physical CPU and memory observations remain available.
[Controller selection](fleet-readiness-return-route.md#controller-selection)
distinguishes qualified endpoints that share a first DNS label using registered
local aliases or an explicit SSH target.
When the collector receives an unavailable or stale observation, it records an
`observation_error` and publishes no resource measurements for that host.
Peer snapshot errors distinguish invalid JSON from fields that fail the expected
schema and report a structural location without including payload values.
Observations retain their measurement times through same-minute reuse and peer collection.

## Readiness hand-over

The readiness sweep runs on the keeper only. Its unit ends with `pg-fleet-series push-ready`, which copies every registry worker's `host-ready/<id>.json` over the registry SSH or WSL route to each other worker's `~/.local/state/plangraph/host-ready/`. The report is copied unchanged, so `checked_at` stays the time of measurement and the reader's age check stays true. Each file is written beside its name and renamed into place. A host that cannot be reached leaves one journal line and the other hosts still receive their reports. A WSL host receives one report per call. A worker that knows itself by an alias of its registry id also receives its own report again under that alias, with only the `host` field renamed, because the reader requires the file name and `host` to equal its own id.
