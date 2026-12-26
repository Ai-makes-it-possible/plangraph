## Critical-path stall alerts

`python3 tools/crit_path_stall.py --config CONFIG` reads the keeper snapshot
and last activity of open transitive dependencies of `plangraph:RT-P1-E2E`
(`--target` overrides it). Only `claimed` and `in_review` items alert: idle time
must strictly exceed 12h or 24h (override with `--thresholds FIRST SECOND`,
positive increasing durations). Alerts go to the owner (falling back to
`claimed_by`) and `routing` (`--routing` overrides it) through the signed fleet bus;
the check never mutates keeper state.

`crit-path-stall.json` beside the configured keeper database deduplicates each
alert level (first/second) and recipient within an episode keyed by target, state, last activity and
epoch. New activity or state resets the episode; successful deliveries are
saved individually with atomic replacement, and a local flock serializes runs.
Changing threshold durations does not resend a delivered level. Episode history
is retained when an item leaves the candidate set, so unchanged activity cannot
replay on re-entry. Timestamps without a timezone are interpreted as UTC.
A crash between delivery and saving can replay a message. The optional
`plangraph-crit-path-stall.timer` runs its matching service every 30 minutes
(`Persistent=true`). `--dry-run` prints pending alerts without sending messages
or creating/updating state, locks or directories.

## Renewed claims

The same service runs `plangraph keeper-policy claim-watchdog --config CONFIG`.
It prints the critical-path and renewed-claim results separately. The service
uses its existing `PG_URL` and `PG_TOKEN_FILE` with a router credential. The
native Keeper handles `POST /v1/claim_watchdog` through its authenticated writer.
`--shadow` forces a readout of the decisions and suppresses sends and releases.

The watchdog reports renewed, live claims after two hours from acquisition or
the most recent work in that epoch. The work record uses attributed evidence,
incidents, definition updates, spawner runs and verified `Plan-Item` trailers on
the registered repository's lane refs. A renewal updates the lease and records
its epoch in the same transaction. The watchdog reports incomplete lane reads
and holds the claim while a required observation is unavailable.

Keeper's private config accepts an optional `claim_watchdog` object with
`alerts`, `release`, and `routing_principal`. Both switches default to false.
When alerts are enabled, the named router's pass delivers one message per idle
episode to routing and the holder. At six hours, release is eligible for
priorities 9 and 10. In shadow mode the digest reports `would_release`.

A protected decision can hold an exact epoch with the cell
`HOLD idle-claim PROJECT:KEY EPOCH UTC-EXPIRY`. The release transaction checks
the live claim, recent work, pinned refs and dated hold, then records the
incident and release together. Alert dispatch uses stable message IDs and
remembers successful dispatches in `claim-watchdog.json` beside the config.
