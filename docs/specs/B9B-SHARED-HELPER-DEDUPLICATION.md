# B9B-SHARED-HELPER-DEDUPLICATION

- plan_source. Supplied item contract, 21 December at 12.33 UTC. SHA-256 of supplied title 14aa933760719759776bde8c578ec896340e06f4a349c124d4b255f6cdb9c1c1
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 2f245999a619de1419ead46c8e627be5637f9ab0204f33288f5ff3956a58c6a0
- tree SHA-256. 11055bee514967ce5b534c994e7af792a5a4f783568e6d7ab9f6ba2ae8cb48de
- evidence_after_deploy. Attach B9A guard output from the merged tree and the per-caller ownership audit.

## Objective

Consolidate equivalent Rust VCS, atomic write, redaction, regular-file open and id/time helpers under one owner per group.

## Decision sources

Use the 3 December duplicate inventory alongside the B9A gate. The initial set below is backed by main. `docs/specs/DUP-GATES.md` assigns the ownership schema and duplicate gate to B9A. `docs/specs/CAPABILITIES-PER-CHANGE-FRAGMENTS.md` assigns future per-change registry fragments to its own migration. Main currently has the flat command catalog under `capabilities.toml`. Resolve Q1 and Q2 before dispatch.

## State and ownership

Git callers retain their directory, arguments, environment mode and diagnostic projection. The watchdog alone reads its local `active`, `pending.json`, `queue.json`, `routing.ok` and `push.ok` state in `rust/worker-core/src/bin/flow-watchdog.rs`. The user service runs that same account’s executable. Replace the fixed temporary name and umask-derived mode with private same-directory atomic publication. Published Unix files have mode 0600 under a normal 022 umask. Preserve existing on-disk fields, marker existence checks and ordering. A failed replacement leaves the prior record readable. Redaction runs before clipping. Keep head/tail and byte/character limits with the callers as parameters of the shared owner. One regular-file opener refuses non-regular files and checks the opened handle while retaining in-scope caller diagnostics. Centralize clock conversion with explicit units and preserve caller-specific saturation/error and ID validation rules. Preserve all on-disk formats.

## Call paths

Use the production sites at `rust/pg-spawnd/src/writer_control.rs::git`, `rust/plangraph-cli/src/deploy_manifest/stamp.rs::git_bytes`, `rust/worker-core/src/bin/flow-watchdog.rs::atomic`, `rust/worker/src/output_redact.rs::redacted_head`, `rust/pg-spawnd/src/evidence_row.rs`, `rust/worker-core/src/fleet_series.rs::open_regular`, `rust/plangraph-cli/src/state_shadow/local.rs::open_regular`, `rust/plangraph-cli/src/land/main_gh.rs::now_secs` and `rust/plangraph-cli/src/merge_close_unit.rs::now_secs` as the first verified groups. Repoint each once and remove equivalent local cores. Keep behavior-specific adapters and record the reviewed callers per row. Extend exact ID caller inventory from the original duplicate report before declaring the entire group done.

- E1. Shared helper contracts and affected native callers.
- E2. Watchdog state publication.
- E3. Installed B9A range gate.

## Reuse

Extend the shared Git capture in `rust/worker-core/src/git.rs::git_bytes` without changing its existing callers. For the stamp caller, select isolated capture and run `rust/worker-core/src/host_command.rs::isolate_git` inside the shared owner before spawning. Keep the stamp adapter’s byte capture, I/O classification and its Git diagnostic projection. For writer comparison, keep its inherited Git environment and strict UTF-8 projection. Return the same generic launch and command failure messages without stderr at `rust/pg-spawnd/src/writer_control.rs::git`. Use the public `rust/worker-core/src/run/record_io.rs::atomic_write_private_in_existing_dir` for watchdog state and `rust/worker-core/src/redact.rs::redact` for redaction before caller-specific clipping. Move the stronger regular-file implementation from fleet history to the public worker-core owner. Retain caller-specific wrappers if they only project errors or limits.

## Tests

- X1. E1, changed. cargo target shared_helpers::shared_helpers_preserve_behavior_and_ownership. Asserts B1's observable result. File rust/worker-core/tests/shared_helpers.rs — new.
- X2. E2, changed. cargo target flow_watchdog::watchdog_concurrent_publish_keeps_complete_records. Asserts B2's observable result. File rust/worker-core/tests/flow_watchdog.rs — changed.
- X3. E3, changed. cargo target shared_helper_ownership::shared_helper_registry_accepts_owners_and_refuses_duplicate. Asserts B3's observable result. File rust/pg-policy/tests/shared_helper_ownership.rs — new.


## Non-goals

B9A owns the gate implementation. The dedup lane keeps feature-specific behavior and does not widen credential or filesystem access.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Exercise Git byte/text/error parity with inherited and isolated environments, redaction before whole-codepoint clipping, regular file and refused link/FIFO, and epoch bounds. Build and run the spawner, CLI and standalone worker checks for the repointed paths. | X1 |
| B2 | E2 | Drive the installed command with concurrent publication. Read the complete state and marker files as the service account, assert mode 0600 under umask 022, and verify distinct temporary files and readable prior data on failure. | X2 |
| B3 | E3 | Launch the installed pg-policy capabilities range check on a committed fixture with the five owners. Assert acceptance, then plant an equivalent implementation under a different path and assert the real gate refuses it and identifies the duplicate owner. | X3 |

Publish the verified inventory with the one-owner mapping per group and a disposition for every original inventory row. Run the Rust fixtures and the authorized B9A guard on each independently landable slice. Until Q1 is settled, the card names the verified first set and requires amended scope if the source inventory adds callers.

Wait for the B9A executable and registry contract before dispatch. Invoke the installed pg-policy binary from its own integration test through Cargo’s binary path. The worker-core crate tests behavior only. Run the card packages serially, including the separate worker workspace manifest. Test rows X1, X2, X3 appear in the card command and tree.

The docs-map row denotes the content-derived mapping file. Resolve its canonical path from the new source rule and freeze the exact path in the dispatch card when the source grouping is settled.

## Questions

- Q1. Which inventory defines the full caller list? Default: attach the 3 December report and reconcile its exact ID, time and equivalent Rust call sites before dispatch. Option B: approve the main-verified groups as a first slice and give remaining ID/time callers their own exact scoped card.
- Q2. Which registry schema will be active? Default: wait for the B9A keyed registry and use the root owner declarations as requested. Option B: if the per-change fragment migration lands first, register through its accepted fragment loader and rebase the scope.
