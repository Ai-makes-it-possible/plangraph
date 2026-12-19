# Renew claims backed by the live batch-to-writer roster

plan_source: Keeper digest for plangraph:ORCH-CLAIM-HEARTBEAT-LIVE-ROSTER, D-6614, D-6623, D-6624 and D-6806. Prior implementation evidence on the batch orchestration lane at 6b72cbdf1 and bed688abf.
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: 7a667661554cdba3ee0b8a69952c20dea1635e8b7d946fdfaf511ae996ebca87
tree SHA-256: e4e89fe25486c3e90b4b18e30511140cdffe0f65e3684fe17a58cbc5b9ff675b
evidence_after_deploy: With the roster owner's approved fixture and a separately authorized live tick, reconcile every reported item key against its current lease and associated live writer or open pull request.

## Objective

Renew the orchestrator's current claim epochs for the items still held by a live batch, and report the outcome for each held key.

## Decision sources

- The keeper digest makes the batch-to-writer roster owner the source of the membership contract for native and Claude lanes. Before dispatch, obtain the owner's approved schema, publication path and representative rows for current writer, successor and open pull request. The earlier Rust implementation on the batch orchestration lane supplies a reference and fixtures. Use those fixtures to verify the owner-confirmed publication and membership semantics. Bind each member to its typed item key and each batch to a stable writer launch ID and/or repository plus PR number. If the owner cannot provide the current contract or its readers cannot obtain an authoritative snapshot, do not enable renewal.
- Use the keeper's authenticated `whoami` and current snapshot fields `key`, `state`, `claimed_by`, `epoch`, `lease_until`, and the keeper's merge/close state. Use the current keeper principal, and renew only its own unexpired held epochs. Keep the keeper's existing state eligibility and fencing as the final authority (`src/plangraph/keeper/api.py:544–550`, `src/plangraph/keeper/store_verbs.py:365–405`, `docs/KEEPER.md:176,529–531`). A claim's delegate label or a similarly named principal grants no selection.
- D-6614 sets priority. D-6623 and D-6624 are train history. Current repository landing instructions and D-7266 take precedence over any premise that a live batch must be listed on an alpha/beta train. A verified open PR for the roster's exact repository/number can support its unmerged member keys before merge queue landing. A branch name, old PR title, or unauthenticated checkout alone is insufficient. Follow the existing ownership handoff rule from router 3.64 by using the roster's current owner binding.

## State and ownership

The command is a one-shot read, intersection, and bounded write. It owns no scheduler, leases or local key file. The roster owner publishes immutable membership for a read; the fleet/forge supplies current liveness; the keeper alone mutates lease expiry. Take one current claim snapshot and one roster snapshot per pass. Coalesce duplicates by item key, retaining one authoritative keeper epoch. A native run needs positive owner-side liveness for its exact ID. A Claude lane needs a current fleet launch bound to an active runtime session on its owner host. A matching open PR independently qualifies its roster members. Preserve eligible deploy-pending work only when the keeper explicitly says the same claim still needs renewal and the owner supplies positive live work; never renew merged items waiting only for a close audit. Empty or unreachable live sources are reported distinctly. For partial observation, renew only positively proven keys and return a degraded result that lists every unverified held key. On missing or malformed keeper identity or authoritative roster, send zero writes.

Sort keys, send batches of at most 200, and match every reply by sent key and epoch. Emit `renewed`, `skipped` or `refused` with item, epoch, outcome and reason; include new expiry on success. Unknown, duplicate, missing or mismatched replies cannot count as renewed. On a transport failure mark each key in that chunk unconfirmed, report later independent chunks, and exit nonzero. Reuse the same idempotency value for a retry of an identical HTTP request within the pass; an epoch change needs a new snapshot. `--dry-run` reads the same inputs and prints `would_renew` with zero writes.

## Call paths

1. Add `plangraph claim-heartbeat [--dry-run]` to the Rust dispatcher in `rust/plangraph-cli/src/port_commands.rs::dispatch`. Bind the roster adapter to the single published owner source. For historical membership, use the owner-approved typed export, where available. Keep any unknown membership as unverified. Use the owner snapshot for every invocation.
2. Resolve native and Claude live IDs using the existing fleet inventory (`rust/pg-spawnd/src/agent_view.rs::execute` and owner-side status) and verified open PRs through the existing GitHub client/CLI boundary. Match with roster membership. Use stable launch ID across Claude transcript rotations. If the roster switches owners during handoff, immutable evidence for the old owner does not renew the new batch. Existing CI repair ownership in `rust/plangraph-cli/src/ci_watch/batch_failure.rs::Owners` documents the handoff relation; reuse it if the owner identifies that JSON as the authoritative source, adding typed membership to that source rather than writing a parallel store.
3. Feed the intersection to `v1/heartbeat_batch` using `rust/plangraph-cli/src/keeper_events.rs::Client` for authenticated HTTP and its existing timeouts. Extend the client narrowly for the fenced write. The keeper CLI/API and lease semantics remain the public authority.

## Reuse

Use the keeper's existing idempotent batch verb and the fleet's owner/status probes. The earlier batch lane's `claim_heartbeat.rs` exposes the join and per-key reports; reuse the applicable code with the owner's current typed contract. Reuse current item-key parsing and batch brief identity from `rust/pg-spawnd/src/batch_writer_brief.rs::typed_keys` at the source if roster publication needs it. Do not extract keys from arbitrary PR prose.

## Tests

- `claim_heartbeat_joins_all_members_of_native_claude_and_pr_batches` drives the Rust CLI against fixtures for both writer kinds, an inherited Claude runtime, a PR-only open lane, and an ignored closed PR. Assert all member keys appear, including the non-first key of each batch, and each is renewed at most once. Verify unrelated claimant, expired epoch, merged close-only, and absent batch never write.
- `claim_heartbeat_reports_partial_keeper_and_liveness_failures` drives the CLI through a member inventory larger than 200 and an owner that cannot be reached. Compare the exact outgoing keys and epochs with per-key reports for stale epoch, malformed/missing result, unavailable chunk, and later success. All unconfirmed rows give nonzero exit; only verified members send a write.
- `claim_heartbeat_dry_run_uses_same_roster_without_writing` drives the same client with owner-approved typed fixtures. Compare the planned intersection with live mode; assert zero POSTs in dry-run and on missing authority. The manual predecessor cannot cover either typed join or per-key failure.

## Non-goals

`ORCH-CLAIM-HEARTBEAT-TIMER` owns scheduling. `PH-ORCH-GUARDS` owns dispatch and reaping. This command does not claim, release, change an epoch or decide ownership.

## Acceptance

Run `cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test claim_heartbeat`. Before the first production invocation, publish the roster owner's confirmed schema and a redacted dry-run showing one native and one Claude lane, PR-only evidence where available, and all held-key outcomes.
