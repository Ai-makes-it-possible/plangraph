# LE-MERGE-LOCK-UNORDERED-STARVES-A-BATCH

plan_source: Keeper digest, D-7292, the pipeline-plan ruling after PR 1507 round 8, and D-7207.

base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a

card SHA-256: 90661fc56cc6269be76d2bbd6bf4ed679e37b91302f4ced42caf5abe2f58441a

tree SHA-256: 2ccd7416f745b32270f503dc3ce5e145f0a655223c27d7614f3d2060d3a9b143

evidence_after_deploy: Run the Keeper lock wait report over a full 24-hour live window. Publish longest wait, grants, expired tickets and ready-order inversions, with zero inversions among simultaneously ready tickets.

## Objective

Grant each repository merge lease to the earliest eligible ready batch and report the time each ticket waited.

## Decision sources

- The ordering decision is D-7292. D-7266 and AGENTS.md:47 put active landing through PRs against main and the forge merge queue. The Keeper lease orders controlled landing attempts and supplies ordered inputs to LAND-PARALLEL-TRAINS-COMBINE. The forge queue retains its authority. Derive the review tier from protected-base policy over the actual implementation paths. Require two distinct reviewer families outside all writers and the strict fix-tail vote when policy classifies the part as strict. No self-declared tier.
- rust/worker/src/keeper.rs::HttpKeeper::acquire_merge_lock and src/plangraph/keeper/api_routes.py::worker_write use the percent-encoded repository segment. src/plangraph/keeper/store_merge_locks.py::_land also acquires and releases this same lease and checks the stored generation before journal mutations. Preserve default worker wire fields and role, repo and principal-scoping from src/plangraph/keeper/worker_policy.py::check_lock_project. The ticket identity is repository, canonical batch ID and full head SHA, with ownership bound to the authenticated caller and owner nonce. Use the immutable prepared landing input for a trusted exact head and the managed landing caller's current-head, required-check and review facts. Only a permitted landing steward can submit or refresh that proof. The general worker door cannot assert readiness for someone else's batch.
- Read the reverted branch at 59bb2c76a, rust/plangraph-cli/src/landing/queue.rs::decide and landing/queue/lease.rs::acquire. Reuse its ticket ordering and ready-head proof fixtures. Reuse the base native redaction in rust/worker-core/src/redact.rs for diagnostics and port the prior owner-input shape fixture. The attempt computed writes in Rust while Python owned the transaction and refusal mapping. D-7207 and the pipeline-plan ruling require both to move to Rust. Use explicit typed ticket fields and dedicated tables in place of the prior owner encoding and pseudo-repository queue row.

## State and ownership

The Keeper Postgres schema is authoritative. Add one Rust-owned ticket table with repository, batch, head, principal-bound owner, arrival sequence, enqueue and lease expiry timestamps, and an exact-head readiness expiry. Add a bounded grant/expiration history with the original enqueue and actual grant or expiry timestamps, the ready-set size and an inversion counter computed at admission. Keep the live fencing generation in the existing merge_locks row. Use a monotonic database sequence to break equal timestamps. A same-head retry refreshes ticket TTL/readiness without changing arrival. A replaced head discards its old proof and ticket and enters at the tail. An expired ticket is marked expired, never granted. A not-ready ticket retains its arrival until expiry but yields to the oldest currently ready ticket. A waiting result is a committed state change. Same-owner lease renewal checks the generation and never jumps the waiting queue to take a new generation. Only matching owner and generation may release. Preserve generation after release. Legacy requests keep their current owner/token contract and defer while an eligible ticket is queued.

Rust opens and closes the Postgres transaction, holds the same per-schema advisory write lock as src/plangraph/keeper/db_pg.py (immediate transaction path), rechecks stored principal, validates body, expires tickets, selects priority, updates ticket/lease/history and commits. Use the same schema and server-side configuration as the Keeper Store. In-process Rust binding receives the trusted Store context and authenticated principal, with no caller-supplied DB location. Preserve non-lock journal mutations' fencing check against the same merge_locks row and serialize those mutations with the same lock. Check structured refusals and preserve HTTP status, safe diagnostics, audit attribution, and release response shape. Rust raises the existing Refused class through the binding. Validate before writes. Transport, connection and timeout errors roll back. Serialize an audited refusal without publishing a successful grant. Retain at least seven days of terminal history, purge older terminal rows opportunistically under a bounded maintenance step, and never purge an active ticket.

## Call paths

Install a server-side Rust extension with an ABI-compatible binding for the four existing Store methods, using one binding call line in store_merge_locks.py after deleting their Python bodies. At api_routes.py::worker_write, replace the lock-specific dispatch block with one Rust-bound Store dispatcher call. Preserve percent-decoding and existing HTTP results in that dispatcher. Keep the _land method calls, including legacy journal action inputs. The binding supplies both outer and inner method variants with their original authorization/audit conventions. The module owns the actual Postgres operations and typed refusal conversion. Use the deployed Keeper installation path and schema migration lifecycle. Deploy the native artifact and additive schema before allowing ticket-aware clients, and prove the server loads the installed artifact before switching traffic. No second lease service or legacy transaction fallback. Add POST /v1/locks/{repo}/waits as a read-only operation handled by the same native dispatcher. Authorize authenticated repo-scoped router/system principals, constrain hours to 1 through 168, and expose it as plangraph keeper lock-waits. Accepting waits performs no lease or queue mutations. Report covered window, sample count, longest wait, ready inversions and expirations in stable JSON and concise text. Propagate waiting separately from transport failure through the worker and managed landing caller, returning the ticket identity and retry eligibility without retaining any additional held lock.

## Reuse

Keep existing lease owner normalization and generations, native Postgres TLS support in rust/plangraph-cli/Cargo.toml, and the current Store principal identity and audit contracts. Use the previous branch's synthetic readiness, ordering and credential-shape cases as Rust fixtures. Keep external forge API reads outside the DB lock. Bind accepted results to the exact head and expiry before entering the transaction.

## Tests

- keeper_merge_lock::http_fifo_waiting_commit_and_report uses a deployed-style HTTP Keeper on disposable Postgres and the real worker/managed wire. A holds the fence while B and C register and C retries faster. Release and require A, B, C generation order, persisted waiting across an injected reconnect, and exact waits and zero inversions from the read-only report.
- keeper_merge_lock::expired_or_replaced_head_yields_and_stale_release_refuses tests checked readiness identity, skipped not-ready/expired tickets, head replacement, legacy caller deferral, token renewal, and the journal mutation's fenced contract.
- keeper_merge_lock::parallel_grants_and_refusal_audit_match_old_contract drives multiple connections plus cross-principal, revoked-principal, malformed and overscoped inputs. Inject an error after ticket write and verify lease, ticket and history roll back together. Exercise both keeper HTTP and land journal aliases.
- keeper_merge_lock::upgrade_wires_native_transaction_before_ticket_clients checks fresh and upgraded schema and executable artifact loading with the released Keeper package.

## Non-goals

The forge's merge order, train combination and the unrelated Rust port of landing-journal mutations are separate work.

## Acceptance

Run the card command with the disposable Keeper Postgres service available. Obtain the protected-base tier and two independent families' votes. After approved deployment, run the one 24-hour report command. It must show a measurable longest wait and zero grants that overtake any earlier eligible ready ticket.
