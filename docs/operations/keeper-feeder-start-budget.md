# Feeder start budget

`serve-merge-refresh` also serves `/v1/feeder_backoff`, the shared count of
feeder starts per item. Its records are Keeper journal events of the frozen
`apply_revoked` ledger type, keyed to the item and tagged in the payload as
`kind` `feeder_reserved`, `feeder_dispatched`, `feeder_settled`, `feeder_stopped`
or `feeder_released`. The count therefore holds across hosts, restarts, released
claims and item epochs. It needs no schema change, and the offline `admin verify`
command accepts the records. A journal event whose type is itself `feeder_*` is
an unreleased form: a request that would read it is refused and names the type.

- An item gets at most two starts in any rolling hour. An attempt settled as
  `capacity` uses no start.
- Failed starts in a row delay the next one by 10, 30 and 90 minutes, measured
  from the recorded outcome. The third stops the item and appends one
  `incident_appended` event to it, also when the item is done or cancelled by
  then. A success resets the streak.
- A changed item definition (title, description, done criteria, dependencies or
  card) or a new revision of its spec packet on the project's main ref opens a new
  streak. The starts of the last hour still count.
- A reservation without a recorded outcome holds the item as
  `feeder_attempt_unresolved`.
- The spec packets are read by their three file names. Each project repository's
  ref is resolved to one commit, every file is read from that commit with
  `git cat-file --batch-check`, and all of a request's reads share one deadline of
  5 seconds. A reservation records the digest with its commit; only the digest is
  compared, so a moved ref with the same files releases nothing.
- A read of the projection holds the items of a repository that gave no answer as
  `feeder_spec_unavailable` (held, spec not readable), shows their history under
  the last packet a reservation read, and answers the other projects. A `reserve`,
  `release` of a stop or `settle` that needs that repository fails.

`GET /v1/feeder_backoff?fmt=json&project=plangraph` is read-only. It returns the
limits and, per unfinished item with history, the count, streak, stop identity,
next eligible time and unresolved attempts.

`POST /v1/feeder_backoff` takes `op` `reserve`, `dispatch`, `settle` or
`release`. `reserve` and `dispatch` come from the `l1` or `worker` principal that
holds the claims, and `dispatch` names every member of the reservation. `settle`
comes from the principal that reserved the attempt, also after its claim is gone.
`success` needs a dispatch. An `abandoned` settlement may be `capacity` or
`failure`: the feeder decides from its stored state, and without a stored state it
is `capacity`. `reserve` and `dispatch` refuse control characters and backslashes
in `attempt`, `host` and `status`.
`release` comes from the router. It names `key`, a decision `reference` and
either the current `stop`, or an unresolved `attempt` with `proof` that it started
nothing and an item that is no longer claimed:

```json
{"op":"release","key":"plangraph:EXAMPLE","stop":"<stop from the read>","reference":"D-1"}
```
