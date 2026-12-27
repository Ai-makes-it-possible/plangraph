# Installed spawner run queries

Host sync installs `plangraph-spawn` beside `pg-spawnd` in the user bin directory. The launcher uses that sibling even when PATH contains another executable. `plangraph-spawn --version` prints the sibling's package version without opening run state.

The `runstate_generation` fixture installs the launcher from a disposable worker release. Its checkout carries the unit files selected by the real deployment manifest. The fixture supplies the host-sync policy and environment file so release readback can verify timer enablement recorded by a local systemd stand-in. Families that require other site inputs can remain withheld. Its `systemctl` stand-in lists no failed units, because the release asks for retired units that systemd still holds as failed.

Use `plangraph-spawn --state PATH status RUN_ID`, `wait RUN_ID`, `ps`, or `result RUN_ID` to read run metadata. For remote origin receipts these commands use the executing host's lifecycle journal, including for research runs without an item or a placed checkout. Wait follows a completed run's continuation within the original timeout. When a native continuation exists only on the remote target, the parent receipt binds the lookup to that target. The checkout entry `tools/plangraph-spawn` and the Python module remain available for explicit compatibility use. Installed `spawn --wait SECONDS` uses the legacy adapter to admit work, then follows the admitted receipt with the Rust wait. See [Cross-host ps](../spawner-ps.md#owner-projection) for the owner cursor and outage behavior. The compatibility path starts `spawn`, `recheck` and `probe` at [agent priority](run-priority.md); read-only queries keep the caller's.

The spawn adapter uses the longer batch deadline when placement is unknown or the placed Linux writer acquires a claim. A placed direct batch still has time for the local registration envelope.
The blocking spawn adapter gives forwarded batches time for staging, registration and remote cleanup before Rust starts the run wait. Blocking spawn, wait and result print the saved failure diagnostic for settled failures on stderr and return the JSON record on stdout. The adapter resolves its sources from the installed checkout or host registry when the caller has no `PYTHONPATH`.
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

## Local review result capture

The supervisor can bind a remote-free disposable checkout to the registered
source when both contain the same pinned comparison and the checkout is clean
at the exact head. The sealed result remains readable after checkout cleanup.

For reviews pinned to a registered checkout and exact diff, the Rust supervisor
saves the complete rendered answer when the terminal attempt supplies a serving
witness. The private artifact binds the repository, item scope, range, and
attempt, including the manifest and part for split reviews. Its reference
records the answer length and digest after the supervisor reads the artifact
back. Retries clear the prior current reference. The installed queries continue
to return run metadata.

## Checked review owner wire

`pg-spawnd result-owner --stdio` resolves and fetches exact review attempts on
the executing owner. The request is a version 1 JSON envelope with
`assertion_b64` and `signature_b64`. The owner verifies the original assertion
bytes with the OpenSSH `plangraph-result-v1` namespace. Service-managed
`result-trust.json` pins each `issuer_host` to one principal and Ed25519 key.
The private `result-grants.json` records the active issuer, principal, grant,
item and head. Both files live in the spawner's existing host config directory.

The response starts with a big-endian 32-bit JSON header length, then the header
and the number of bytes it declares. Resolve identifies the current attempt.
Fetch requires that attempt and returns the complete digest-checked artifact.
The owner rechecks the record, current grant and validity period before returning
the frame. Refusals return a nonzero status and omit the response frame.

A trusted Unix launcher can pass a connected result channel on descriptor 3
and select it with `PLANGRAPH_RESULT_HANDLE=3`. The installed command
`plangraph-spawn result RUN_ID --checked-item ITEM --checked-head HEAD` uses
that channel and checks the returned scope and both digests. The MCP
`plangraph_agent_result` call accepts `run_id`, `checked_item` and
`checked_head` through an enrolled `pg-spawnd shim`. The public daemon
refuses scoped fetches sent directly to its socket. Ordinary status, wait
and run-result metadata queries need no result grant.

The Unix owner reads trust and grant files relative to one verified directory
descriptor. Unsupported permission models hold owner authorization. Retry a
signature-verifier availability error. An invalid assertion requires a fresh
valid request. The checked answer has one unquoted HEAD field. Its verdict
and head are verified again after redaction and on owner read-back.

## Split-review item credit

Pinned patch measurement reports item ownership per changed entry, including
both names in a rename chain. Ambiguous entries retain their candidate item
keys for attribution. The planner keeps its range-wide fallback grouping when
it cannot group the full comparison by item.

A configured split-review supervisor submits per-item decisions after it
seals the roster and ownership record. Credit uses the assignments selected
by the split join, including verified replacements and compatible prior-head
results. The generation records pinned contract-reader edges and explicit
holds for unresolved items. A bare citation to a pinned reader path with
spaces can hold credit for the affected item. Attributing a negative decision
through that reader requires an in-scope citation at the verified reader line.
Fully covered items can be delivered independently.

The Rust outbox uses the exact Keeper round and head and preserves the
immutable request on retry. See the [checked owner wire](#checked-review-owner-wire)
for remote artifact retrieval. Follow the
[split-review receipt read-back](../keeper-operations.md#split-review-receipt-read-back)
to verify the stored outcome.
