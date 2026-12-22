# LE-KEEPER-LOGS-A-TRACEBACK-PER-CLIENT-HANGUP

- plan_source. Batch sb5, pipeline-plan-1100 order, 2026-12-21 at 10:33 UTC. Keeper item `plangraph:LE-KEEPER-LOGS-A-TRACEBACK-PER-CLIENT-HANGUP` in the supplied order.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 2d76bf0a3ce77151dce167412531a263f72d2d30b6e1d0fc5bee8c76bf954718
- tree SHA-256. 914c1697d593a020188995e8489cd01718244ca6fa87d5cf7aa270c65a85066a
- evidence_after_deploy. After the next authorized deployment, capture 30 minutes of the keeper invocation journal, count client_hangup and verify zero ConnectionResetError tracebacks.

Implementation follows D-7207. Put new behavior in Rust and retire redundant Python by deletion after its supported callers switch.

## Objective

Count a keeper client reset as one journal line while preserving diagnostic tracebacks for unexpected handler failures.

## Decision sources

`src/plangraph/keeper/api.py::KeeperHTTPServer` uses `ThreadingHTTPServer`, and `src/plangraph/keeper/api.py::KeeperHandler._request` and its `_escape` already account for exceptions inside the request. D-7018 concerns resets in the outer socketserver path. Classify on the exception type and its socket stage, with no reliance on message text.

## State and ownership

The server owns the per-connection reporting path. Return immediately after emitting one fixed `client_hangup` record for a classified reset. Preserve the default error handler and active exception context for every other failure. Keep client input and peer details out of the journal entry.

## Call paths

Install a Rust callable around `src/plangraph/keeper/api.py::make_server` before invoking `src/plangraph/keeper/daemon.py::run`. The callable delegates the existing positional and keyword arguments, installs the native `handle_error` on the returned server instance and returns that server. The daemon calls the factory at `src/plangraph/keeper/daemon.py:124`. The original factory starts the reaper at `src/plangraph/keeper/api.py:813–821`. The wrapper installs the handler after the factory returns and before the HTTP thread starts at `src/plangraph/keeper/daemon.py:148–151`. The post-start callback at lines 164–165 remains available for readback and existing merge refresh work. A binding failure stops the factory-started reaper, closes the new listener and aborts startup before the HTTP thread exists. Drive the outer socketserver error boundary and preserve single counting for each reset.

## Reuse

Reuse the embedded call registration in `rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon.rs::serve` and the scoped callable and exception-preserving call machinery in `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/daemon.rs` and its `batch.rs` sibling. Preserve the original bound default handler and invoke it with the active exception for failures outside the classified case. Keep journal aggregation in the keeper deploy readback.

## Tests

`reset_mid_request_emits_one_client_hangup` forces a TCP reset on a partially sent request and waits for deterministic handler completion. `unrelated_handler_failure_keeps_traceback` injects a fixture handler failure at the same server error boundary and verifies traceback plus no extra hang-up count. `reset_before_ready_callback_is_counted` holds the actual post-start callback on a barrier, connects to the listening server, resets a partially sent request, and checks one counted line and zero reset tracebacks before releasing the callback. A normally completed request is the control.

| ID | Rust test | File | Tree status |
| --- | --- | --- | --- |
| X1 | `reset_mid_request_emits_one_client_hangup` | `rust/plangraph-cli/tests/keeper_http_errors.rs` | new |
| X2 | `unrelated_handler_failure_keeps_traceback` | `rust/plangraph-cli/tests/keeper_http_errors.rs` | new |
| X3 | `reset_before_ready_callback_is_counted` | `rust/plangraph-cli/tests/keeper_http_errors.rs` | new |

## Non-goals

Keep ordinary request status, audit and unrelated exception handling intact.

## Acceptance

Run the card command and retain the journal measurements specified in the header after deployment.

Resolve each `docs-map.d/<...-fragment>.map` placeholder to the filename derived from its exact source path before implementation. The matching tree row supplies the source and destination (`CONTRIBUTING.md:517`).

## Open questions

- Which disconnect types count? Default proposed: the reported connection resets raised by socket I/O. Option: include broken pipes after a fixture demonstrates the same caller behavior and single counting.
- Does a production entry point still use the direct Python daemon? The proposed default uses the installed Rust launcher. If another production entry point exists, migrate its launcher to Rust before rollout.
