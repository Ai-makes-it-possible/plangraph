# AUTOOS-OUT-S2-BREAKER-TAILDROP

- plan_source. Supplied item contract, 21 December at 12.33 UTC. SHA-256 of supplied title a5f4012fd44393095f40abbef53df16288a5b124a8bb9ae49667fdab2c33b4c1
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 95b4b6d8b8747da4bad4461cfcc3d4608ca367965a0d71f11f1ee2948d246697
- tree SHA-256. 1bcd1ff1f5390dbd32a75c894f35816bde2e5b09f12ecbf54a909063c4651783
- evidence_after_deploy. Attach fixture proof and the witnessed reviews. Live unit handover is separately authorized.

## Objective

Extend the existing Rust unit breaker with bounded execution and legacy state import, and give the shared Taildrop inbox one Rust fetcher and sorter.

## Decision sources

D-5847 and the withdrawn PR #868 supply the reference behavior. D-7207 supersedes the old Python edit permission. Reuse the archive's breaker, Taildrop, migration, and deployment examples as source material. The archive deployment examples are historical. The canonical unit follows `docs/specs/LE-CTX-WATCHDOG-ONE-HOST-UNREACHABLE-STOPS-FLEET.md:27` and the direct checkout entry checked by `deploy/bootstrap.sh:261`. The admitted breaker already lives in `rust/worker-core/src/bin/unit-breaker.rs::wrap`. Evolve that implementation and preserve its existing installed executable. The native CLI currently dispatches compatibility commands through `rust/plangraph-cli/src/port_commands.rs::dispatch`.

## State and ownership

The breaker owns its per-unit record and resets under the same lock as wrap. Replace the unbounded child wait in `rust/worker-core/src/bin/unit-breaker.rs::child` with a 120-second default deadline. Accept an explicit `--timeout-seconds N` before the child delimiter, with integer N from 1 through 3600. On expiry terminate and reap the child process tree, emit a timeout diagnostic, record one unsuccessful attempt under the existing failure policy, and return 124. Import legacy regular records under an import lock shared with S5, then the relevant per-unit lock. Preserve active records and the legacy source. Write completion evidence only after all records are imported or explicitly accounted for. Preview creates no lock, marker or destination. A failed write leaves a retriable import with no completed marker. Agree marker and lock paths with S5 before dispatch.

The Taildrop service owns one lock held through fetch and sort. Fetch defaults to 30 seconds and accepts the same bounded `--timeout-seconds N` syntax. On expiry stop and reap the fetch, skip sorting, release the lock, and report fetch unavailable through the existing nonfatal result. A later invocation can retry the same files. A sorting failure retains the source for retry and exits nonzero. Use exclusive no-replace destination creation and preserve file mode. Skip symlinks and never open received file contents. Report invalid owner names through `unsorted` and flatten control characters in logs.

## Call paths

`unit-breaker` continues to own wrap, status and reset. `plangraph unit-breaker` delegates those calls to the same installed binary. `plangraph migrate-breaker` delegates to its native import command via the installed executable resolver agreed in Q2. `plangraph taildrop-sort` calls the single sort implementation. Preserve archived owner-prefix parsing, collision suffixes, and Tailscale `file get` behavior. `setup apply` writes Linux service/timer files from `setup/manifest.toml`; activation and retirement follow a separate operator step. Deploy only Taildrop service and timer entries in this slice. Keep the canonical ctx-watchdog service and timer outside breaker deployment. Drop both archived breaker templates and any instruction in `docs/unit-breaker.md` to apply them to the canonical watchdog.

- E1. Installed breaker wrap and import.
- E2. Installed Taildrop sorter.
- E3. Setup manifest rendering.
- E4. Installed CLI invalid invocation.

## Reuse

Keep breaker output handling in `rust/worker-core/src/bin/unit-breaker.rs::child`. Preserve inherited stdout, line-by-line stderr forwarding, the bounded last nonblank diagnostic and the ordinary exit and signal status mapping. Follow only the Unix process-group setup and termination pattern at `rust/worker-core/src/host_command.rs:261` and `rust/worker-core/src/host_command.rs:302`, then reap the child. Enforce the deadline independently of stderr reads, including when the pipe is silent. Reserve the buffered `rust/worker-core/src/host_command.rs::capture` path for Taildrop fetch. Use `rust/worker-core/src/lockfile.rs::lock_for` for bounded lock ownership and `rust/plangraph-cli/src/atomic.rs::write` for CLI-owned private records where applicable.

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
| B1 | E1 | Invoke wrap/status/reset and legacy import. Assert the 120-second default and reject out-of-range values. Run a blocked child with a one-second override and verify exit 124, full reap and one recorded failure. For an ordinary wrapped command, observe a complete stderr line while the child is still running and confirm inherited stdout, the last nonblank diagnostic and the original exit status. Check active record preservation, repeat import and missing completion evidence after a partial failure. | X1 |
| B2 | E2 | Drive `taildrop-sort` with concurrent fake fetchers, collision, invalid names, a destination symlink and a stalled fetch. Assert the 30-second default and a one-second override, one active fetch, full reap, lock release, untouched payload, no overwrite and retryable source. | X2 |
| B3 | E3 | Render the Linux unit manifest into a temporary home, verify one Taildrop service and timer use the installed CLI and no ctx-watchdog override is installed, then repeat without writes or activation. | X3 |
| B4 | E4 | Call the installed CLI with invalid breaker, import and sorter options, then assert explicit usage and no state creation. Keep checks for unshipped commands in the same fixture. | X4 |

Record a failing-first assertion or supported non-reproduction for each of Haiku 3, 7, 8, 9 and MiMo Pro 5, 8 after Q1. Preserve the named review evidence and one-seat readability target from the brief. Fold review and CI evidence into the authorized GO.

Run the card check. Test rows X1, X2, X3, X4 appear in the card command and tree.

The PR #868 slices share the CLI declaration, command dispatch, CLI tests and command catalog. Rebase each slice against the current contents and merge the additions by command, including any landed S3 registration. S2 and S5 also share the setup manifest.

The docs-map row denotes the content-derived mapping file. Resolve its canonical path from the new source rule and freeze the exact path in the dispatch card when the source grouping is settled.

## Questions

- Q1. Which record supplies the six verbatim findings? Default: attach the original findings export before dispatch and map each finding to a test assertion. Option B: obtain owner-approved replacement evidence for any unavailable finding.
- Q2. Which import handoff and installed binary lookup should S2 and S5 share? Default: existing installed breaker with one native import mode and a shared typed marker checked by S5. Option B: move breaker ownership into a reusable worker-core library first and route both executables through it. Refresh this card and the S5 card together if that option changes paths.
