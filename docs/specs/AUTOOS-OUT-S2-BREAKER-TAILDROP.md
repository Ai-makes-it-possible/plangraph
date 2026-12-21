# AUTOOS-OUT-S2-BREAKER-TAILDROP

- plan_source. Supplied item contract, 21 December at 12.33 UTC. SHA-256 of supplied title a5f4012fd44393095f40abbef53df16288a5b124a8bb9ae49667fdab2c33b4c1
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 1bbf57d899011729a29e74ae235fb0ec315c332edddbe27bb731fe7282973922
- tree SHA-256. 98390ad9ef581f9349d0326dacd55306e1112c0236d04ab89abb9e5abc18f7de
- evidence_after_deploy. Attach fixture proof and the witnessed reviews. Live unit handover is separately authorized.

## Objective

Extend the existing Rust unit breaker with bounded execution and legacy state import, and give the shared Taildrop inbox one Rust fetcher and sorter.

## Decision sources

D-5847 and the withdrawn PR #868 supply the reference behavior. D-7207 supersedes the old Python edit permission. Reuse the archive's breaker, Taildrop, migration, and deployment examples as source material. The admitted breaker already lives in `rust/worker-core/src/bin/unit-breaker.rs::wrap`. Evolve that implementation and preserve its existing installed executable. The native CLI currently dispatches compatibility commands through `rust/plangraph-cli/src/port_commands.rs::dispatch`.

## State and ownership

The breaker owns its per-unit record and resets under the same lock as wrap. Import legacy regular records under an import lock shared with S5, then the relevant per-unit lock. Preserve active records and the legacy source. Write completion evidence only after all records are imported or explicitly accounted for. Preview creates no lock, marker or destination. A failed write leaves a retriable import with no completed marker. Agree marker and lock paths with S5 before dispatch.

The Taildrop service owns one lock held through fetch and sort. Fetch has a bounded deadline. The advertised fetch-unavailable path reports the failure and exits without inventing a successful fetch. A sorting failure retains the source for retry and exits nonzero. Use exclusive no-replace destination creation and preserve file mode. Skip symlinks and never open received file contents. Report invalid owner names through `unsorted` and flatten control characters in logs.

## Call paths

`unit-breaker` continues to own wrap, status and reset. `plangraph unit-breaker` delegates those calls to the same installed binary. `plangraph migrate-breaker` delegates to its native import command via the installed executable resolver agreed in Q2. `plangraph taildrop-sort` calls the single sort implementation. Preserve archived owner-prefix parsing, collision suffixes, and Tailscale `file get` behavior. `setup apply` writes Linux service/timer files from `setup/manifest.toml`; activation and retirement follow a separate operator step. Use the tracked service template as the effective watchdog entry. Retain the archived standalone override only if a supported deployment still installs it. Confirm that in Q2 and remove the unused template from the card if only one owner is needed.

- E1. Installed breaker wrap and import.
- E2. Installed Taildrop sorter.
- E3. Setup manifest rendering.
- E4. Installed CLI invalid invocation.

## Reuse

Use `rust/worker-core/src/host_command.rs::capture` from both crates for bounded subprocess capture. Keep breaker transitions in its current binary. Use `rust/worker-core/src/lockfile.rs::lock_for` for bounded lock ownership and `rust/plangraph-cli/src/atomic.rs::write` for CLI-owned private records where applicable.

## Tests

- X1. E1, changed. cargo target unit_breaker::breaker_timeout_and_legacy_import. Asserts B1's observable result. File rust/worker-core/tests/unit_breaker.rs — changed.
- X2. E2, changed. cargo target taildrop::taildrop_fetch_sort_and_retry. Asserts B2's observable result. File rust/plangraph-cli/tests/taildrop.rs — new.
- X3. E3, changed. cargo target setup_contract::taildrop_setup_is_idempotent. Asserts B3's observable result. File rust/plangraph-cli/tests/setup_contract.rs — changed.
- X4. E4, changed. cargo target cli::breaker_and_taildrop_validate_invocation. Asserts B4's observable result. File rust/plangraph-cli/tests/cli.rs — changed.


## Non-goals

Keep cost accounting and namespace relocation with S3 and S5. Carry no Python change or live host action.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Invoke wrap/status/reset and legacy import. A blocked child leaves no running retry. Assert threshold, active record preservation, repeat import, and missing completion evidence after a partial failure. | X1 |
| B2 | E2 | Drive `taildrop-sort` with concurrent fake fetchers, collision, invalid names, a destination symlink and a stalled fetch. Assert one active fetch, untouched payload, no overwrite and retryable source. | X2 |
| B3 | E3 | Render the Linux unit manifest into a temporary home, verify one service and timer use the installed CLI, and repeat without writes or activation. | X3 |
| B4 | E4 | Call the installed CLI with invalid breaker, import and sorter options, then assert explicit usage and no state creation. Keep checks for unshipped commands in the same fixture. | X4 |

Record a failing-first assertion or supported non-reproduction for each of Haiku 3, 7, 8, 9 and MiMo Pro 5, 8 after Q1. Preserve the named review evidence and one-seat readability target from the brief. Fold review and CI evidence into the authorized GO.

Run the card check. Test rows X1, X2, X3, X4 appear in the card command and tree.

The PR #868 slices share the CLI declaration, command dispatch, CLI tests and command catalog. Rebase each slice against the current contents and merge the additions by command, including any landed S3 registration. S2 and S5 also share the setup manifest.

The docs-map row denotes the content-derived mapping file. Resolve its canonical path from the new source rule and freeze the exact path in the dispatch card when the source grouping is settled.

## Questions

- Q1. Which record supplies the six verbatim findings? Default: attach the original findings export before dispatch and map each finding to a test assertion. Option B: obtain owner-approved replacement evidence for any unavailable finding.
- Q2. Which import handoff and installed binary lookup should S2 and S5 share? Default: existing installed breaker with one native import mode and a shared typed marker checked by S5. Option B: move breaker ownership into a reusable worker-core library first and route both executables through it. Refresh this card and the S5 card together if that option changes paths.
