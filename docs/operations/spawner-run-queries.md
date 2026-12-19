# Installed spawner run queries

Host sync installs `plangraph-spawn` beside `pg-spawnd` in the user bin directory. The launcher uses that sibling even when PATH contains another executable. `plangraph-spawn --version` prints the sibling's package version without opening run state.

Native writers use the same-release `plangraph-spawn` for review route
previews and seat submissions. A preview whose remaining candidates are all
refused can defer the review with the per-leg reasons from the dispatcher.

Use `plangraph-spawn --state PATH status RUN_ID`, `wait RUN_ID`, `ps`, or `result RUN_ID` to read run metadata. For remote origin receipts these commands use the executing host's lifecycle journal, including for research runs without an item or a placed checkout. Wait follows a completed run's continuation within the original timeout. The checkout entry `tools/plangraph-spawn` and the Python module remain available for explicit compatibility use. Installed `spawn --wait SECONDS` uses the legacy adapter to admit work, then follows the admitted receipt with the Rust wait. See [Cross-host ps](../spawner-ps.md#owner-projection) for the owner cursor and outage behavior.
Never use `pgrep -f` wait loops, including in writer/seat briefs: they can match
the waiting shell itself. Wait reads atomic run records, not process names;
its timeout stops waiting, not the writer. Process waits use `plangraph wait-pid`
(exact `--pid` or `--pid-file`, never a process-table cmdline scan), and
`host_ready` probes non-unit sessions with `plangraph wait-pid --check --pid-file`
for `.pid` targets or exact `pgrep -x --` otherwise.
Set `env.PG_SESSION_UNIT` to a systemd unit, `.pid` file path, or exact process
name (`comm`) to include a session probe. See the
[WSL readiness and rollout notes](../host-tools.md#three-host-writer-and-review-rollout).
Migration note: a legacy `overflow-hosts.json` `session_unit` is no longer read; readiness
takes the session from `env.PG_SESSION_UNIT` in the host's registry entry, and without it the
session probe is skipped. Move the old value there, and replace a `pgrep -f` command-line
substring (no longer matched under `pgrep -x --`) with a systemd unit name
(`.service`/`.scope`/etc.), a `.pid` file path, or the exact process name (`comm`).

## Checkout launch admission

The checkout runner checks its rendered command with `pg-spawnd checkout-launch`
before it creates a process. Rust resolves the executable using the child
working directory and search path, rejects retired model and executable
bindings, and returns the file for the runner to execute. Probe refusals carry
a local `gateway_transport_disabled` fault and leave the provider's quota state alone.

The bundled installed launcher can run reviewer sweeps through this guard and
the Rust probe scope. Custom probe adapters return `gateway_transport_disabled`
for reviewer sweeps.
