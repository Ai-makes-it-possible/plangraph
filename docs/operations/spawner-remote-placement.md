# Spawner remote placement

Placement tests start with a fixture host registry. The
`placed_host_identity_is_scrubbed_by_both_test_entry_points` regression checks
that the host identity exported by the remote spawn and native review launch is
removed by both the pytest fixture and the Rust Python test launcher.

How a spawn reaches another host: named-host exceptions, the host launch
policy every host reads, explicit overflow and the SSH launch. Placement
ranking is in [the spawner](../SPAWNER.md) and
[placement rules](../placement-rules.md).

A spawn request that names a host needs a matching `host_exceptions` row when
the fleet launch policy lists hosts. Routing records the host, a numeric
`D-<n>` decision, and an `until` date in `YYYY-MM-DD` format. The exception
applies through that date in UTC. Spawn admission and explicit overflow use
the same policy as fleet sessions, including the `FLEET_HOST_POLICY` override.
For installed spawners, set `FLEET_HOST_POLICY` to the policy file or
`PLANGRAPH_FLEET_OPS` to the fleet ops directory. `ROUTER_HOME/ops` and an
installed router's adjacent `ops` directory are also recognized. The host
installer (`host-sync`, or `host-sync --install-host-policy SOURCE` on a host
without the router data checkout) writes a mode-0600 copy at
`${XDG_CONFIG_HOME:-$HOME/.config}/plangraph/fleet-launch-policy.json`, which
`pg-spawnd` reads from every host. A missing default file at a configured fleet
ops location means placement is off. Invalid or unreadable policy, and a host
with neither a configured location nor an installed copy, refuse
caller-selected hosts; the refusal names the `host-sync --install-host-policy`
setup step.

Python MCP and explicit overflow require a local `pg-spawnd` that supports
`host check-spawn-host`. Stage the matching Rust helper with the Python
release using the standard host-sync release bundle. Python resolves it on
`PATH`, in `~/.local/bin`, or in the checkout's `rust/target/release`.
Older helpers refuse explicit targets with an upgrade message. Hosts selected
by overflow placement continue through ordinary transport on mixed versions.

SSH overflow uses `overflow.remote_spawn` with per-call nonce begin/end sentinel
lines around the remote spawn JSON. Only the single bracketed JSON receipt is
accepted; shell-init banners, env-file echoes and JSON after the end are ignored.
Missing, repeated or reversed sentinel pairs report `receipt_unbracketed` without
retrying an already acknowledged spawn. Remote stderr stays private, and the
existing credential-shape masking helper masks receipts before stdout exposure.
Before a remote placement starts a native writer, the spawner resolves the
card's `base_ref` in the named checkout. A branch base that origin's same branch contains
stays as named (the worker pins origin's ref, so a stale local `main` never
replaces it). Any other base commit goes to the target: the commits no `origin`
ref contains travel as a bundle, the origin commits it builds on are fetched
there, and the commit lands on a branch `refs/heads/plangraph-placement/<nonce>`
that becomes the writer's `base_ref`. A run that starts from the target checkout
as it is (no `native-codex`, no `--run-worktree`) and names a checkout needs the
target HEAD at that checkout's commit. Both refuse with
`remote HEAD does not match the card commit` otherwise. A review keeps using its
existing exact base/head bundle path.
Unreadable receipts or receipts without a nonblank remote run ID produce a
local tracking ID, `acknowledged_unknown=true` and `status=unknown` on the
selected host; they are never refused or retried.

## Keeper load bound

On a host with the `keeper` role, `pg-spawnd host keeper-load` answers why the host
takes no new seat or build. `pg-spawnd serve` checks at admission and again immediately
before starting each process, including split seats, queued starts and retries. It reads
the one-minute load per core against the host profile's `cpu_load_threshold` (0.8 by
default). An unreadable role or load produces `keeper_load_unknown`. An absent registry
leaves the role unknown unless a local override establishes it.

A refusal names eligible remote workers with an SSH route and a successful readiness sweep
in the last ten minutes. The daemon reads their worker phases under its `--state`.
`PG_SPAWND_KEEPER_PROC_ROOT` points the daemon at a fixture's load counters in tests.
The Keeper service and `agent.slice` compete under the same scheduler parent. See
[Keeper operations](../keeper-operations.md).
