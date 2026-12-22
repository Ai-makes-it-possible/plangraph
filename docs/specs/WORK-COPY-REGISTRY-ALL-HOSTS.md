# WORK-COPY-REGISTRY-ALL-HOSTS

plan_source: Supplied WORK-COPY-REGISTRY-ALL-HOSTS digest. Requires WORKTREES-ONE-ROOT-PER-HOST.
base commit: 00bd13543
card SHA-256: 97e0af492f92d8ca72901c9dc5d83a85efed425c481dd18b4389cec7a89a2332
tree SHA-256: 6be9bc0522ba7bbca8f8cbb3e7863e274706b977f4edcbe2b87b6fd403e026d9
evidence_after_deploy: Retain a per-host reconciliation and one resume and review receipt with selected host, registered path and matching requested head.

## Objective

Use the existing shared work-copy registry to place resumed runs and reviews on a verified host that already holds the requested checkout.

## Decision sources

The existing PostgreSQL table already records checkout lifecycle, including a public run lookup in rust/worker-core/src/work_copies/store.rs::run_copies and local reconciliation. Its configured operation and cross-connection tests are on main. The uncovered behavior is lookup at production placement. Filter candidates by canonical host, project, run identity, requested commit and a usable lifecycle state. When the target host reopens the path, verify its Git identity, exact head and cleanup/ownership state. For review choose a read-only checkout or hold the existing checkout against removal for the review lifetime. Apply capacity, trust and private checkout policy before affinity.

## State and ownership

Keep the existing table and per-host reconciliation lock. A successful resume or review observes use; a refused candidate retains its row and reason. Do not equate a failed probe with a complete scan or delete a vanished row silently. Reconciliation records missing or orphan state. The lifecycle owner remains authoritative. Recheck the candidate on the receiver before claiming it, and release any hold on refusal, completion or recovery.

## Call paths

E1 is the registry lookup and reconciliation in the work-root CLI. E2 runs through the native resume CLI and its remote receiving guard. E3 is review preparation and checkout release, including retries with a pinned head. Native writer review passes the verified affinity through its own preflight and spawn, with the same conflict owner pin and receiving-side checks as the existing remote switch. Fall back through normal placement and configured drive ordering when a copy is genuinely unavailable and policy permits a different checkout.

## Reuse

Use public rust/worker-core/src/work_copies.rs::existing_run for the existing path-bound lookup and extend its module with a public candidate lookup. Reuse the placement safeguards in the existing remote resume and review paths. The remote review switch remains authoritative for allowing remote review.

## Tests

| Test | Entry | Case | File | Label | Named test or probe | Expected result |
| --- | --- | --- | --- | --- | --- | --- |
| X1 | E1 | B1 | `rust/worker-core/src/work_copies_tests.rs` | changed | `affinity_candidates_exclude_vanished_and_wrong_head_rows` | Drive PostgreSQL across two connections. Create, observe, reconcile and remove independently owned registered rows. Verify candidate identity and the reported vanished state. Fail the selected case when the required PostgreSQL fixture is unavailable. |
| X2 | E2 | B2 | `rust/pg-spawnd/tests/native_resume_route.rs` | changed | `resume_prefers_verified_registered_host_with_room` | Exercise local and remote resume with fixtures for a valid candidate, stale head, unusable host and registry outage. Assert no wrong-host launch or duplicate checkout. |
| X3 | E3 | B2 | `rust/pg-spawnd/src/cli_review_tests.rs` | changed | `review_reuses_registered_checkout_only_at_the_requested_head` | Drive review with another host ranked first, then invalidate the matching path. Assert recorded host and exact Git head, then safe fallback and release of the hold. |

## Non-goals

The existing work-root creator owns registration of external adapters. Preserve the current remote review switch and private-checkout rules.

## Acceptance

Run the card checks with the repository PostgreSQL fixture provisioned and require three executed cases. On all registered hosts run plangraph work-root --reconcile and compare discovery with plangraph work-root --copies. New copies all have rows, vanished rows are visible, and the live resume and review receipts prove affinity where the verified host admits.

```sh
sh -ec 'one() { result=$(cargo test --offline --locked --manifest-path rust/Cargo.toml -p "$@") || { printf "%s\n" "$result"; return 1; }; printf "%s\n" "$result"; printf "%s\n" "$result" | grep -Eq "^test result: ok[.] 1 passed; 0 failed; 0 ignored;"; }; one pg-worker-core --features test-support --lib affinity_candidates_exclude_vanished_and_wrong_head_rows; one pg-spawnd --test native_resume_route resume_prefers_verified_registered_host_with_room; one pg-spawnd --bin pg-spawnd review_reuses_registered_checkout_only_at_the_requested_head'
```

## Open questions

- Q1. Should a configured but unavailable registry permit legacy placement, or make affinity-dependent requests wait? Default: wait for an existing-session resume with no independently verified location, and permit normal isolated review placement when its exact head and policy can be verified.
