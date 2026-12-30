# Fleet readiness return route

## Controller selection

The collector prefers `~/.local/state/plangraph/host-ready/<host-id>.json` on the
collecting worker. A current report that rejects readiness is final. If the
local report is missing, expired or invalid, the collector can read the original
report from one trusted controller.

On the collecting worker's `self` entry in the existing version 1 host registry,
set `env.PG_FLEET_READY_CONTROLLER` to a registered canonical ID or alias to opt
in explicitly. An unset key retains discovery through a unique `keeper`
deployment role. A configured value must resolve unambiguously. The selected
entry must identify a distinct host and supply an existing POSIX SSH or WSL guest
route. A controller with local transport needs an explicit usable SSH target.
When the controller is unavailable the collector reports the reason and leaves
readiness and disk headroom unavailable.

On the selected controller the filename uses the measured worker's canonical
ID. The report must name that exact ID, carry the sweep's original timestamp,
and contain a valid readiness verdict. Registry aliases select routes. The
collector keeps both the observation identity and the report identity intact.

## Peer observation command

`pg-fleet-series observe HOST-ID` serves an observation for the registry's own
canonical ID. Both commands use the same effective run inventory, honoring
`PLANGRAPH_SPAWN_STATE` then `XDG_STATE_HOME` before the default state path.
When a variable is absent from the process, the receiver checks the corresponding
key on its own registry entry. Use the same overrides for the timer and SSH
receiver when the inventory lives outside the default path.

The receiver can reuse the timer's current-minute observation with its original
timestamp. With no current snapshot it measures in memory, without taking the
timer's snapshot lock or creating files. The timer owns snapshot publication
and can wait up to three seconds for another timer to finish its write.

Both peer observation and controller reads use a five-second limit for the SSH
call and a four-second process limit on the destination, including inside a WSL
guest. The destination must have `/usr/bin/timeout` and, for an observation,
`~/.local/bin/pg-fleet-series` with the `observe` command. If the executable is
absent or reports the older sample-only usage, the collector reads the timer
snapshot within the same caller deadline. The ordinary identity and freshness
checks still apply to that snapshot. A failed, malformed or timed-out observation
from a supported receiver produces a refusal.

## Placement request freshness

The collector checks readiness after the history writes and again before the
private placement request is atomically replaced. If evidence expires while the
request is staged, it restages without the expired readiness and disk values.
Physical observations and writer occupancy keep their original meaning.

In the request, `capabilities.checked_at` remains the original sweep's Unix
seconds and `capabilities.checked_at_subsec_nanos` carries its fractional part.
Readers that use only whole seconds continue to load this request. The feeder
still evaluates its existing whole-second readiness field.
