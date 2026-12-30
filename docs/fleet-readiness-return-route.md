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

Two configured fully qualified endpoints can share a first DNS label across
different domains. Exact local addresses and registered aliases still identify
the local endpoint. When a route uses a short name, the collector also checks
its qualified forms against the registry.

On the selected controller the filename uses the measured worker's canonical
ID. The report must name that exact ID, carry the sweep's original timestamp,
and contain a valid readiness verdict. Registry aliases select routes. The
collector keeps both the observation identity and the report identity intact.

The controller SSH call has a five-second limit. The Linux destination runs
the report read under a four-second timeout, including inside a WSL guest.
Two WSL routes on a shared Windows endpoint can name distinct distributions
or explicit Windows accounts. A same-distribution route with an implicit
account is ambiguous. Loopback destinations are refused.

## Placement request freshness

The collector checks readiness after the history writes and again before the
private placement request is atomically replaced. If evidence expires while the
request is staged, it restages without the expired readiness and disk values.
Physical observations and writer occupancy keep their original meaning.

In the request, `capabilities.checked_at` remains the original sweep's Unix
seconds and `capabilities.checked_at_subsec_nanos` carries its fractional part.
Readers that use only whole seconds continue to load this request. The feeder
still evaluates its existing whole-second readiness field.
