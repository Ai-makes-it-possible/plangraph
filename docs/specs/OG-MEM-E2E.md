# OG-MEM-E2E

- plan_source. Supplied keeper contract, as recorded in this item's reviewed batch draft. SHA-256 4c92c4d701857093fa46ad11775835f6d2edcc8849eb1e1b68db0e57c4c41256
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 640e9601cce36ad9651c2c70b2b2a9ffa9f36ff166b0420138093e2f197786e8
- tree SHA-256. 688698a60edeaa2d0dc05ed24037905f6586af3b2cb4bb3ea93617033521912c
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

Use `rust/og-memory/src/mock_transport.rs::MockTransport` through the public `og_memory::io::MockTransport` in the graph integration test. `rust/og-memory/src/io.rs:14` gates that export. Run the integration target with the existing `mock` feature declared in `rust/og-memory/Cargo.toml:11`. The spawner's canned `Fake` in `rust/pg-spawnd/src/memory_legs_tests.rs:5` verifies CLI argument and envelope handoff only. Run the production memory validation, publish, recall and project-filtering functions against one shared transport with two independent caller contexts. Its reads return persisted records across projects so the test depends on the production filter.

## Entry points

- E1. Non-Claude spawner brief and completion submission.
- E2. Production memory publish and recall using shared mock storage.
- E3. Installed scanner CLI over two independent state roots.

## Tests

The entry marker `changed` identifies an acceptance change in the spec renderer. The tree labels the corresponding test implementation as new.

- X1. E1, changed. cargo target pg-spawnd::memory_legs::tests::enabled_non_claude_writer_recalls_and_submits_on_shared_mock. Asserts B1's observable result. File `rust/pg-spawnd/src/memory_legs_tests.rs`.

- X2. E2, changed. cargo target writer_graph::project_scoped_recall_uses_saved_transport_state. Asserts B2's observable result. File `rust/og-memory/tests/writer_graph.rs`.

- X3. E3, changed. cargo target binary_scan::later_file_scans_after_outage_without_duplicate_graph_facts. Asserts B3's observable result. File `rust/og-memory/tests/binary_scan.rs`.

## Non-goals

Keep exporter read-only and keep fixture and live evidence free of credentials. Host settings are owned by the approved deployment step and stay outside the repository write set.

## Acceptance

Require the spawner handoff, production graph recall and scanner regressions in CI before host GO. The live report includes verified, duplicate and blocked counts per host, convergence lag, resumption, constraint recall, supersession, concurrent-write loss, startup token count and project isolation. Duplicate replay keeps graph counts stable. An outage exits nonzero and recovers. Actual cross-host behavior remains a live check.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Verify the enabled spawner runs the correct scoped brief and submits its actual envelope at completion. A recording double asserts the handoff only. | X1 |
| B2 | E2 | Generate two project fixtures with a shared slug and different content. Publish through production validation from caller A. Recall through production project filtering from B on the same mock graph, then fail and recover a write and distinguish retained-blocked from saved. | X2 |
| B3 | E3 | Run the scanner binary with separate state roots against a stateful fixture transport. Persist actual submitted records, implement read-back and dedup evidence as state changes, cause an outage, recover it, then replay and assert unchanged graph counts. | X3 |

Run the card's `check_cmd` from the repository root. Every named test must report its own passing result. A missing, filtered or ignored test fails the command.

## Questions

The listed defaults are proposals for the owner to confirm before dispatch.

- Q1. Which host settings should carry the launch flag? Default. Use the effective host-owned reliability settings and verify every approved daemon, including any explicit environment override. Option. Use an approved per-service environment setting and verify its precedence.
