# LE-KEEPER-LOGS-A-TRACEBACK-PER-CLIENT-HANGUP

- plan_source. Batch sb5, pipeline-plan-1100 order, 2026-12-21 at 10:33 UTC. Keeper item `plangraph:LE-KEEPER-LOGS-A-TRACEBACK-PER-CLIENT-HANGUP` in the supplied order.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. e933925969407bd3203f09e93ec2baf8ad792ac33148282c16eb8fecd5ab6afc
- tree SHA-256. 3cfe85bc4297f382e4a6a24b82070f51db465bc88e794e18b5b3b02392a40742
- evidence_after_deploy. After the next authorized deployment, capture 30 minutes of the keeper invocation journal, count client_hangup and verify zero ConnectionResetError tracebacks.

Implementation follows D-7207. The D-7358 valve allows at most ten changed Python lines per pull request and applies only to an approved merge blocker. Any remaining compatibility handoff needs the applicable authorization before implementation.

## Objective

Count a keeper client reset as one journal line while preserving diagnostic tracebacks for unexpected handler failures.

## Decision sources

`src/plangraph/keeper/api.py::KeeperHTTPServer` uses `ThreadingHTTPServer`, and `KeeperHandler::_request` and `::_escape` already account for exceptions inside the request. D-7018 concerns resets in the outer socketserver path. Classify on the exception type and its socket stage, with no reliance on message text.

## State and ownership

The server owns the per-connection reporting path. Return immediately after emitting one fixed `client_hangup` record for a classified reset. Preserve the default error handler and active exception context for every other failure. Keep client input and peer details out of the journal entry.

## Call paths

Install on the production server instance through the Rust daemon-ready binding before accepting requests. Drive the real socketserver boundary and account for request-level catches so the same socket termination yields one count.

## Reuse

Reuse actual server startup in `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/daemon.rs::ready` and `src/plangraph/keeper/daemon.py::run`. Keep journal aggregation in the existing keeper deploy readback.

## Tests

`reset_mid_request_emits_one_client_hangup` forces a TCP reset on a partially sent request and waits for deterministic handler completion. `unrelated_handler_failure_keeps_traceback` injects a fixture handler failure at the same server error boundary and verifies traceback plus no extra hang-up count. A normally completed request is the control.

## Non-goals

Keep ordinary request status, audit and unrelated exception handling intact.

## Acceptance

Run the card command and retain the journal measurements specified in the header after deployment.

## Open questions

- Which disconnect types count? Default proposed: the reported connection resets raised by socket I/O. Option: include broken pipes after a fixture demonstrates the same caller behavior and single counting.
- How should the legacy direct Python daemon acquire the handler? Default proposed: use the installed native daemon for production and require the migration prerequisite for any other production entry point. Option: an authorized one-line call into Rust if the direct entry point remains supported.
