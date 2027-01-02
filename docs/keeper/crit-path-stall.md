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

The watchdog reports live claims renewed in the current work window after two
hours without work. A claim acquisition, an epoch change or a return from review
starts a new window. Work includes attributed evidence, incidents, definition
updates, spawner runs and verified `Plan-Item` trailers on lane refs in the
project and its configured track repository. A writer run token's work counts
for its bound item and epoch. Each renewal records the lease and observation in
one transaction. The command follows the Keeper's continuation cursor across
bounded pages and exits with an error if any claim observation is incomplete.

Keeper's private config accepts an optional `claim_watchdog` object with
`alerts`, `release`, and `routing_principal`. Both switches default to false.
When alerts are enabled, the named router's pass delivers one message per idle
episode to routing and the holder. With alerts on, a release sends a separate
message to the same recipients. At six hours, release is eligible for priorities
9 and 10. In shadow mode the digest reports `would_release`.

A protected decision can hold an exact epoch with the cell
`HOLD idle-claim PROJECT:KEY EPOCH UTC-EXPIRY`. The Keeper ledger validates the
new hold and requires a router principal to record it.
A later withdrawal or supersession
retires the hold even when its D-id appears later in a list. A malformed hold naming the claim
leaves its eligibility unreadable. The release rechecks the live claim and
repository refs after the external reads. Keeper fetches and parses the
protected decisions at a pinned origin commit outside the request lock. The
release transaction checks origin's main head with a five-second budget. If
the head changed, cannot be confirmed or the [decision log is broken](../decision-record.md#read-decision-text),
the claim stays with its current
holder and the observation is reported as `hold_unreadable`.
Keeper records the incident, release, and any release notice in one transaction
using the ordinary release's project and track floors.

The scheduled command budgets 20 seconds per run for pending release notice
requests, sends, and acknowledgements. If the budget expires, the claim scan
continues and the command exits nonzero. An interrupted pass saves the ID of its
last completed attempt in `claim-watchdog-pending.json` beside the config. The
next pass resumes after that ID and, if time remains, wraps to the oldest
outstanding notice through the saved ID. A busy receipt lock or a send cut short
by the shared deadline leaves that notice next in line. A malformed cursor
restarts delivery from the oldest outstanding notice.

A notice stays eligible for retry for 24 hours after release. Keeper retains
the audit row after expiry. Dispatch uses stable message IDs and remembers each
successful send in `claim-watchdog.json` beside the config. Keeper acknowledges
a notice after both recipients' sends are accepted.
