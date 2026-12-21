# B9B-SHARED-HELPER-DEDUPLICATION

- plan_source. Supplied item contract, 21 December at 12.33 UTC. SHA-256 of supplied title 14aa933760719759776bde8c578ec896340e06f4a349c124d4b255f6cdb9c1c1
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 757bc3b92bb9c28642cff062b20cb9031b54f72464a0b9bde8c2e2e6fed21653
- tree SHA-256. 12ca8d40816edb4649f5314d61e047c7b4fa17f208a108f0cc4de3bccbbe98fe
- evidence_after_deploy. Attach B9A guard output from the merged tree and the per-caller ownership audit.

## Objective

Consolidate equivalent Rust VCS, atomic write, redaction, regular-file open and id/time helpers under one owner per group.

## Decision sources

Use the 3 December duplicate inventory alongside the B9A gate. The initial set below is backed by main. `docs/specs/DUP-GATES.md` assigns the ownership schema and duplicate gate to B9A. `docs/specs/CAPABILITIES-PER-CHANGE-FRAGMENTS.md` assigns future per-change registry fragments to its own migration. Main currently has the flat command catalog under `capabilities.toml`. Resolve Q1 and Q2 before dispatch.

## State and ownership

Git callers retain their directory, arguments, timeout and error contracts. Atomic state replacement keeps a same-directory temporary file, existing mode policy and lifecycle; a failure leaves the prior record readable. Redaction runs before clipping. Keep head/tail and byte/character limits with the callers as parameters of the shared owner. One regular-file opener refuses non-regular files and checks the opened handle while retaining in-scope caller diagnostics. Centralize clock conversion with explicit units and preserve caller-specific saturation/error and ID validation rules. Preserve all on-disk formats.

## Call paths

Use the production sites at `rust/pg-spawnd/src/writer_control.rs::git`, `rust/plangraph-cli/src/deploy_manifest/stamp.rs::git_bytes`, `rust/worker-core/src/bin/flow-watchdog.rs::atomic`, `rust/worker/src/output_redact.rs::redacted_head`, `rust/pg-spawnd/src/evidence_row.rs`, `rust/worker-core/src/fleet_series.rs::open_regular`, `rust/plangraph-cli/src/state_shadow/local.rs::open_regular`, `rust/plangraph-cli/src/land/main_gh.rs::now_secs` and `rust/plangraph-cli/src/merge_close_unit.rs::now_secs` as the first verified groups. Repoint each once and remove equivalent local cores. Keep behavior-specific adapters and record the reviewed callers per row. Extend exact ID caller inventory from the original duplicate report before declaring the entire group done.

- E1. Shared helper contracts and registry audit.
- E2. Watchdog state publication.

## Reuse

Use public `rust/worker-core/src/git.rs::git_bytes`, `rust/worker-core/src/run/record_io.rs::atomic_write_private_in_existing_dir` and `rust/worker-core/src/redact.rs::redact` where their contracts match. `rust/worker-core/src/lib.rs` and `rust/worker-core/src/run/mod.rs` export the relevant modules. Check the private-write contract against the watchdog's output modes before adopting it. Move the stronger regular-file implementation from fleet history to the public worker-core owner. Retain caller-specific wrappers if they only project errors or limits.

## Tests

- X1. E1, changed. cargo target shared_helpers::shared_helpers_preserve_behavior_and_ownership. Asserts B1's observable result. File rust/worker-core/tests/shared_helpers.rs — new.
- X2. E2, changed. cargo target flow_watchdog::watchdog_concurrent_publish_keeps_complete_records. Asserts B2's observable result. File rust/worker-core/tests/flow_watchdog.rs — changed.


## Non-goals

B9A owns the gate implementation. The dedup lane keeps feature-specific behavior and does not widen credential or filesystem access.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Exercise Git byte/text/error parity, redaction before whole-codepoint clipping, regular file and refused link/FIFO, and time conversion including epoch bounds. Assert the B9A ownership audit identifies each public owner and rejects a planted duplicate. | X1 |
| B2 | E2 | Drive state publication through the installed command with concurrent writes. Observe complete records, preserved mode contract and no reuse of another writer's temporary file. | X2 |

Publish the verified inventory with the one-owner mapping per group and a disposition for every original inventory row. Run the Rust fixtures and the authorized B9A guard on each independently landable slice. Until Q1 is settled, the card names the verified first set and requires amended scope if the source inventory adds callers.

Run the card check. Test rows X1, X2 appear in the card command and tree.

The docs-map row denotes the content-derived mapping file. Resolve its canonical path from the new source rule and freeze the exact path in the dispatch card when the source grouping is settled.

## Questions

- Q1. Which inventory defines the full caller list? Default: attach the 3 December report and reconcile its exact ID, time and equivalent Rust call sites before dispatch. Option B: approve the main-verified groups as a first slice and give remaining ID/time callers their own exact scoped card.
- Q2. Which registry schema will be active? Default: wait for the B9A keyed registry and use the root owner declarations as requested. Option B: if the per-change fragment migration lands first, register through its accepted fragment loader and rebase the scope.
