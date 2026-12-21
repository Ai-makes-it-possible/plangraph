# LE-KEEPER-LOGS-A-TRACEBACK-PER-CLIENT-HANGUP

- plan_source. Batch sb5, pipeline-plan-1100 order, 2026-12-21 at 10:33 UTC. Keeper item `plangraph:LE-KEEPER-LOGS-A-TRACEBACK-PER-CLIENT-HANGUP` in the supplied order.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. ed99ab6347cd6036fad5d144e275a8fcc4f693d530391b3a15029eaecd36b3d8
- tree SHA-256. 001111fbf09affe2dfcfc96c98614a427eabbb8055588d683134648cd364ad60
- evidence_after_deploy. After the next authorized deployment, capture 30 minutes of the keeper invocation journal, count client_hangup and verify zero ConnectionResetError tracebacks.

Implementation follows D-7207. Put new behavior in Rust and retire redundant Python by deletion after its supported callers switch.

## Objective

Count a keeper client reset as one journal line while preserving diagnostic tracebacks for unexpected handler failures.

## Decision sources

`src/plangraph/keeper/api.py::KeeperHTTPServer` uses `ThreadingHTTPServer`, and `KeeperHandler::_request` and `::_escape` already account for exceptions inside the request. D-7018 concerns resets in the outer socketserver path. Classify on the exception type and its socket stage, with no reliance on message text.

## State and ownership

The server owns the per-connection reporting path. Return immediately after emitting one fixed `client_hangup` record for a classified reset. Preserve the default error handler and active exception context for every other failure. Keep client input and peer details out of the journal entry.

## Call paths

Install a Rust callable around `src/plangraph/keeper/api.py::make_server` before invoking `src/plangraph/keeper/daemon.py::run`. The callable delegates the existing positional and keyword arguments, installs the native `handle_error` on the returned server instance and returns that server. The daemon constructs it at line 123 before starting the reaper or HTTP thread. Its post-start `ready` callback at lines 149–165 is reserved for readback and existing merge refresh work. A binding failure closes the new listener and aborts startup. Drive the outer socketserver error boundary and preserve single counting for each reset.

## Reuse

Reuse the embedded call registration in `rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon.rs::serve` and the scoped callable and exception-preserving call machinery in `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/daemon.rs` and its `batch.rs` sibling. Preserve the original bound default handler and invoke it with the active exception for failures outside the classified case. Keep journal aggregation in the keeper deploy readback.

## Tests

`reset_mid_request_emits_one_client_hangup` forces a TCP reset on a partially sent request and waits for deterministic handler completion. `unrelated_handler_failure_keeps_traceback` injects a fixture handler failure at the same server error boundary and verifies traceback plus no extra hang-up count. `reset_before_ready_callback_is_counted` holds the actual post-start callback on a barrier, connects to the listening server, resets a partially sent request, and checks one counted line and zero reset tracebacks before releasing the callback. A normally completed request is the control.

## Non-goals

Keep ordinary request status, audit and unrelated exception handling intact.

## Acceptance

Run the card command and retain the journal measurements specified in the header after deployment.

## Open questions

- Which disconnect types count? Default proposed: the reported connection resets raised by socket I/O. Option: include broken pipes after a fixture demonstrates the same caller behavior and single counting.
- Does a production entry point still use the direct Python daemon? The proposed default uses the installed Rust launcher. If another production entry point exists, migrate its launcher to Rust before rollout.
