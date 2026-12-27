# Feature live probes (D-5050)

## Release acceptance checks

Use `plangraph close-proof points PROJECT:ITEM` to read the current done criteria
from Keeper and display its points. Declare the points' checks in
[`acceptance.d/`](../acceptance.d/README.md). For a writer run with its merged
landing record locally available, host-sync runs due checks after publishing an
activation and on healthy ordinary ticks. `plangraph close-proof run PROJECT:ITEM`
runs the same due checks for one item on the verified local release.
An ordinary tick checks the active release while a newer main revision waits
for its checks, canary or a schema decision.
CI runs `plangraph close-proof validate-acceptance ROOT` against the checkout to
check that declared tests exist and declared programs belong to the release inventory.
Keeper reads passing Rust test cases from the merge queue’s JUnit shards and
from later queue runs whose commits are on main. For tests inside a module, use
the fully qualified case name that nextest reports.
Research goals list their output paths in backticks. Keeper reads every named
result from the same pinned main tree before accepting the goal.

Keeper compares the current item, the pinned main ref, the chain records and
the local activation before the write. It compares remote observations in the
controller’s protected run copy with the revision and activation times reported
by that computer through release receipts. The shared chain stores install
observations in each computer's `install.json` and Keeper results in `outcome.json`.
The serving daemon carries the controller's landing to the installers and copies
each installer's receipt back to the controller as `install.<computer>.json`.
Every computer named by a goal must pass its own watch on its current activation.
The merge-close report lists the watch deadline and the checks still due.
For items with several landings, each landing needs green CI and its required
review coverage. The newest installation anchors the watch, whose length is the
longest required by any of the item's landings. A newly discovered landing can
extend a watch that ended early.
The report says “waiting for the landing record” if the newest landing or an
older landing that extends the watch lacks its record.
The close-proof shadow may end only after the landing-record writer is on main.
Host-sync waits to run acceptance probes while Keeper or a state-shadow
instance is reported as installed but not live.
The Keeper service, spawner, feeder and landing units require a 24-hour watch,
including changes that touch only their unit files.

The current revision, activation, acceptance digest, point and computer bind
each observation. A completed command with the expected whole stdout and zero
exit status passes. An output mismatch or nonzero exit fails. Timeout, command
startup failure or unreadable or oversized stdout is unclear and can be retried.
The journal stores the verdict and time. It carries neither command output nor
stderr. Host-sync holds the run's chain lock from before evaluating which probes
are due until each changed item is recorded. A failure remains terminal for
that activation. A watch ends when its checks pass again after the required window.
For each watched item, host-sync keeps the current activation and its most recent
previous passing watch.

## Legacy feature probe service

The runner envelope for an item of kind `feature` carries `live_probe`: an absolute executable argv,
exact expected stdout (including newline), and optional `timeout_secs` (default
30, maximum 300). A keeper query is expressed as a read-only command returning a
small deterministic witness. Exit zero alone is insufficient. Commands are
trusted operator-reviewed configuration, not executable input from workers.

Minimal exported item envelope (the keeper schema/export hook is not installed):

```json
[
  {"key":"plangraph:OVERFLOW", "kind":"feature", "live_probe":{
    "command":["/usr/local/bin/pg-witness","overflow-placement","--since-seconds","86400"],
    "expected":"overflow-placement: witnessed\n"}},
  {"key":"plangraph:SPAWNER", "kind":"feature", "live_probe":{
    "command":["/usr/local/bin/pg-witness","spawner-served-model","--since-seconds","86400"],
    "expected":"spawner-served-model: witnessed\n"}}
]
```

These are example query-adapter contracts, not bundled executables or claims of
live success. The first must find a real overflow placement on the configured target
within 24h. The second must join a completed spawner run with its served-model
witness, verifying requested and actually served model identity within 24h;
configuration or a model-list response alone is not evidence. Return nonzero or
different stdout if no matching record exists. Use fixture adapters in tests;
never contact production while testing.

Build `cargo build --release -p pg-worker-core --bin pg-live-probe` under `rust/`.
Install the binary as `/usr/local/bin/pg-live-probe`, provision a locked-down
`pg-live-probe` account and read-only query adapters, and export reviewed item
envelopes to `/etc/plangraph/live-probes.json`. Install the three units from
`deploy/systemd/` and enable `pg-live-probe.timer` after deployment authorization.
No units are activated by this change. The runner appends and syncs JSONL results;
failures exit nonzero, trigger the alert unit and log at daemon.alert. Operations
must route that syslog priority to its monitored alert sink. Output is bounded
on read; systemd caps output-file size and overall runtime.

### Door integration for the legacy probe service

The engine and item schema are AUTH_DOOR_PATHS. The non-door Rust `close_gate`
requires the latest trusted result for the item to pass, match its current spec,
and be no older than 24h (future results fail). A newer failure invalidates an
older pass. Non-feature kinds retain their existing behavior. `pg-live-probe gate
ITEMS.json JOURNAL.jsonl ITEM_KEY` is the fail-closed adapter (0 pass, 1 refusal); the keeper
must generate a single-item envelope from its authoritative snapshot and read
only the runner-owned journal. Worker-provided result objects are not evidence.
The closing key is mandatory and must occur exactly once in the envelope; empty
or partial exports missing that key are refused. A non-feature item is exempt
only when its matching entry explicitly declares a non-feature kind.

Exact one-line hook required before **every** transition to `done`, inside its
write transaction, after reloading the item:

```python
require_live_probe(item, now)  # trusted adapter invokes pg-live-probe gate; nonzero -> Refused("live_probe", ...)
```

`require_live_probe` is an integration adapter still to be added by an authorized
door editor; it must not shell-interpolate item fields and must fail closed on
missing files, invalid JSON, timeout or nonzero exit. The hook is required on
normal verdict and decision/override close paths, not just submit. Authoritative
item storage/export and evidence attachment also require that authorized change.
Until those hooks land this is a runner + gate primitive, **not enforced keeper
closure**. Journal write access and spec changes require operator authorization;
deploy read-only mounts for the keeper and never let workers append results.
