# Fleet readiness return route

## Controller selection

The collector prefers `~/.local/state/plangraph/host-ready/<host-id>.json` on the
collecting worker. A current report that rejects readiness is final. If the
local report is missing, expired or invalid, the collector can read the original
report from one trusted controller.

On the collecting worker's `self` entry in the existing version 1 host registry,
set `env.PG_FLEET_READY_CONTROLLER` to a registered canonical ID or alias to opt
in explicitly. An unset key retains discovery through a unique `keeper`
deployment role. A configured value must resolve unambiguously. The selected account needs current
reports in its own `~/.local/state/plangraph/host-ready/`: the deploy manifest installs the
sweep timer only for the Keeper role, so install and verify it on any other controller as
described for `host-ready.timer` in [host tools](host-tools.md). The selected
entry must identify a distinct host and supply an existing POSIX SSH or WSL guest
route. A controller with local transport needs an explicit usable SSH target.
When the controller is unavailable the collector reports the reason and leaves
readiness and disk headroom unavailable.

A controller's fully qualified name can share a first DNS label with a local
qualified name in another domain. The collector checks the local registry ID,
all aliases and any SSH target for an exact match before using that distinction.
A qualified local alias or SSH target with the shared label can establish the
distinction. When only a short local name is registered for that label, names
cannot decide, so the collector compares the machine identity
(`/etc/machine-id`) of this computer with the controller's, read through the
same SSH or WSL route. It refuses with `refusing self SSH` when the two are equal
and with `controller identity unproven` when either cannot be read. A short or
malformed destination that could name the local host is refused.

On the selected controller the filename uses the measured worker's canonical
ID. The report must name that exact ID, carry the sweep's original timestamp,
and contain a valid readiness verdict. Registry aliases select routes. The
collector keeps both the observation identity and the report identity intact.

The controller SSH call and each peer snapshot read have a five-second limit.
The Linux destination runs the read under a four-second timeout, including
inside a WSL guest. On a POSIX SSH route the destination shell returns the
timeout's numeric status to the SSH client. The collector maps exit 124 or
137 to `command timed out` on these wrapped reads. Ordinary host commands
report those child exit codes as command failures.
Two WSL routes on a shared Windows endpoint can name distinct distributions
or explicit Windows accounts. A same-distribution route with an implicit
account is ambiguous. The collector compares numeric addresses in canonical
form and refuses loopback, unspecified and ambiguous legacy IPv4 spellings.
The collector also refuses names under `.localhost`, regardless of case,
a trailing dot or WSL guest identity.

## Placement request freshness

The collector checks readiness after the history writes and again before the
private placement request is atomically replaced. If evidence expires while the
request is staged, it restages without the expired readiness and disk values. A host reading
that is older than the reading age limit at that moment is restaged as an old snapshot: no
measurements or capabilities, with the age as its observation error. The
collector uses the registry's writer capacity for that row, so a writer with
capacity reports the stale observation and a registry-closed writer stays closed.

In the request, `capabilities.checked_at` remains the original sweep's Unix
seconds and `capabilities.checked_at_subsec_nanos` carries its fractional part.
An absent fraction means zero nanoseconds. The feeder and native dispatch
evaluate the original sweep at full precision immediately before selection.
A sweep is eligible at exactly 600 seconds of age and is refused at any later
instant. The spawner records that refusal in `placement-shadow/decisions.jsonl`,
whose event timestamp stays in Unix seconds.

The `.localhost` cases in the route tests name the target without a user part, so no test literal has the shape of an address.
