# Feeder placement readiness expiry

The feeder ranks writer hosts from the shared placement snapshot. It reads wall
time at placement evaluation, after the Keeper and landing backlog reads and
after loading the snapshot and the completed-run history. The shared chooser
and the feeder receipt use the same prepared request.

The snapshot stores the sweep time in `capabilities.checked_at` as Unix seconds.
`capabilities.checked_at_subsec_nanos` supplies the original fractional part
when published. An absent fraction means zero nanoseconds for older snapshots.
A supplied fraction must be an integer from 0 through 999,999,999. The feeder
accepts readiness at exactly 600 seconds of age. Future, malformed, or older
readiness excludes the host from ranking and hides its build and state disk
headroom. Current CPU and memory from the independently timed minute sample
can still appear on a refused candidate.

When a host has no shared candidate, its fallback receipt can show build
headroom from a fresh, affirmative host-ready report for that computer. The
fallback reads the original RFC 3339 timestamp at full precision and carries
no rank. A shared candidate with refused readiness keeps its refusal.

The tick of a controller computer takes the winner of the same placement and reads that worker's free memory, build drive and writers; only a worker is a candidate, and a real controller tick refuses `remote_start_not_wired` (see the [feeder](writer-feeder.md)).
