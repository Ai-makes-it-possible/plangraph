# OG-MEM-E2E

- plan_source. Supplied keeper contract for `plangraph:OG-MEM-E2E`, pipeline-plan-1100 order of 2026-12-21 at 12.33 UTC.
- base commit. `00bd13543ca9aec5582899148e1b9d3462cb3acd`.
- card SHA-256. `36ed119177626ce096271c5f4484e5cea284d70271283832fa2318d1a748a58b`.
- tree SHA-256. `7bc7716c77d835b7cbb50957a76edf698406c9c76bd466d499e2b9fdba126b76`.
- evidence_after_deploy. After named-host GO, retain the canary hosts, project, slug, input digests, observed graph revisions, lag and per-host counts in authorized evidence.

## Objective

Prove cross-host recall and automatic propagation of a later memory file using the existing Rust transport.

## Decision sources

D-3811, D-6577 and D-7176 require mock first and named-host GO for live writes and scanning. Wait for OG-MEM-LEGS, OG-MEM-OP-GO and OG-MEM-SYNC. `rust/pg-spawnd/src/memory_legs.rs::enabled` gives explicit environment precedence over reliability settings.

## State and ownership

The spawner owns brief and submit at run completion, and the sync unit owns later-file discovery. The graph owns verified facts and their saved state. Keep pending or retained-blocked observations separate from verified facts. Rollback disables the approved schedules and launch flag on changed hosts and retains graph facts and evidence.

## Call paths

Drive `rust/pg-spawnd/src/memory_legs.rs::inject_configured` and `::after_run`, then the sync command invoked by `deploy/systemd/og-memory-sync.service`. With live GO, enable the effective memory flag for every approved spawner, confirm a non-Claude writer banner and submission, then write a benign unique fact from host A and recall it from host B. Enable the scanner only after that canary and observe a later fixture file sync without a session action.

## Reuse

Use the shared mock graph patterns in `rust/og-memory/tests/writer_graph.rs`, and the per-attempt mock runner in `rust/pg-spawnd/src/memory_legs_tests.rs`. Reuse `rust/og-memory/src/sync.rs::run` through the binary or timer. Coordinate the read-only exporter with KG-ADAPTER, KG-VIEW and PH-M2C-KG.

## Tests

The base has component tests for launch memory and scanner startup. E1 and B1 add the end-to-end assertions for shared recall, later-file propagation and outage recovery.

- E1 · `enabled_non_claude_writer_recalls_and_submits_on_shared_mock` · `rust/pg-spawnd/src/memory_legs_tests.rs` · changed. Drive the real memory injection and completion submission seams with independently scoped host fixtures and one fake transport. Verify the banner, submitted envelope, subsequent recall, project isolation and distinct blocked status.
- B1 · `later_file_scans_after_outage_without_duplicate_graph_facts` · `rust/og-memory/tests/binary_scan.rs` · changed. Invoke the binary with independent host state roots and a mock graph. Add a later file after session completion, trigger sync, force a transport outage and then recover. Verify nonzero refusal, retained-blocked visibility, original source attribution, and equal node and edge counts on replay.

## Non-goals

Keep exporter read-only and keep fixture and live evidence free of credentials. Host settings are owned by the approved deployment step and stay outside the repository write set.

## Acceptance

Require E1 and B1 in CI before host GO. The live report includes verified, duplicate and blocked counts per host, convergence lag, correct resumption and constraint recall, supersession handling, concurrent-write loss, startup token count and project isolation. Duplicate replay keeps node and edge counts stable. An outage exits nonzero and recovers.

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd enabled_non_claude_writer_recalls_and_submits_on_shared_mock && cargo test --locked --manifest-path rust/Cargo.toml -p og-memory --test binary_scan later_file_scans_after_outage_without_duplicate_graph_facts`.

## Questions

The listed defaults are proposals for the owner to confirm before dispatch.

- Q1. Which host settings should carry the launch flag? Default. Use the effective host-owned reliability settings and verify every approved daemon, including any explicit environment override. Option. Use an approved per-service environment setting and verify its precedence.
