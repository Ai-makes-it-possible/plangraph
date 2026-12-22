# PUSH-HOOK-IGNORED-FILES-TEST-BOUND

- plan_source. Original pipeline-plan-1110 batch brief for this item, SHA-256 8a5d6add5d24f82479ab29b4dd81678f017bc6a88f971cc41a030ecaeb29482e.
- base commit. b4d87d161981e440dbc4c97ada4ea11dca9828a1
- card SHA-256. fbfa0f12a7b357bfdf9314d790b785e9977d04cbd363106ef83cb829cf86b460
- tree SHA-256. 9f5b491eb57f7de399210fc9976be4f9102913e121a19e818052aaab594709c6
- evidence_after_deploy. Capture one authorized installed-hook run on a loaded host using the original lane fixture or an equivalent repository fixture. Record total elapsed time, outgoing revision, exit code and any named refusal.

## Objective

Bound the test-bearing push preflight, preserve fail-closed scanning in explicit worktree mode, and make Cargo discovery and early scrub refusal observable through the installed hook.

## Decision sources

- D1. D-5832 and the pushed-blob fix govern actual pushes. `tools/hooks/pre-push:151` reads the outgoing commit, and `tools/hooks/pre-push:606` chooses its diff scope. Ignored and unignored untracked files cannot affect a committed push input. The older instruction to reject a nonignored untracked leak applies to explicit worktree mode under Q1.
- D2. `tools/split/scrub_check.py:340` currently scans tracked files only in a Git checkout. Explicit Rust worktree mode is the remaining place for the ignored/unignored regression. Honor Git ignore semantics for untracked files there and always inspect eligible tracked files.
- D3. The hook returns on scrub refusal at `tools/hooks/pre-push:614`, and lane refs leave before test preflight at line 621. Preserve the train and phase routing at lines 638–646, including the already-scoped skip policy. The test-bearing hook currently waits in an unbounded outer subprocess at line 657, and `tools/preflight.py:84` gives one test family 420 seconds. Keep standalone preflight's existing separate budgets. This item supersedes that wait for hook-launched preflight only. The fast-check host wall-budget spec governs a different entry point.
- D4. D-5846 preserves Cargo discovery for a non-login caller. `tools/hooks/pre-push:460` adds the user Cargo directory. Require Cargo only when the planned preflight needs it. A missing executable refuses immediately with the named Cargo stage. Validate the effective child environment before launching test commands.

## State and ownership

- Implement the adapter after the email scrub scanner checkpoint and before the spec-run item. The email scrub item owns `tools/hooks/pre-push`, `docs/rust-hooks.md`, common policy dispatch, capability registration and the worktree selector. Its E6 module declaration and hook dispatch are completed after the adapter file exists in the same batch, and its X12 runs at that integration checkpoint. This item owns the adapter and both regression targets. Give each source its own one-rule fragment under `docs-map.d/`. Map `rust/pg-policy/src/push_preflight_bound.rs`, `rust/pg-policy/tests/public_scrub_worktree.rs` and `rust/pg-policy/tests/push_test_bound.rs` to `docs/rust-hooks.md`. Use that page's update from the same batch. Resolve each placeholder to the canonical path before issuing executable cards, using the exact source pattern as specified at `CONTRIBUTING.md:518`.
- Start one monotonic deadline before spawning each test-bearing preflight, and apply it through any retry and cleanup inside that child. The historical timing check measures the entire single-ref hook. On expiry, produce a named test-stage failure, stop the entire owned process tree and reap it. Keep the existing temporary checkout cleanup and leave remote refs alone on refusal. Preserve nonzero child failures and already completed diagnostics. Keep timeout, Cargo absence and scrub failure distinguishable.
- Use the pre-push invocation's actual checked ref and inherited environment, including the Cargo directory lookup, then remove hook-local Git variables for the detached worktree as at `tools/hooks/pre-push:647`. Keep isolated worktrees and publication authority with their existing owners. Explicit worktree scanning reports a Git listing failure rather than silently omitting files.

## Call paths

- E1. The explicit worktree mode of the Rust scanner from the first item gets tracked files and nonignored untracked files from Git using NUL-framed index and ignore queries. Check the normal ignored-cache case and a nonignored synthetic finding at this door. A tracked file remains eligible even if it matches an ignore rule. A file absent from the worktree belongs to the commit scan, where the first item's pushed fixtures keep coverage.
- E2. Installed hook preflight from `tools/hooks/pre-push:625`. Replace the unbounded launch with the single call into the Rust deadline adapter. Carry the test-bearing selector, outgoing head, working directory and effective Cargo path. A scrub refusal launches no tests. A lane or no-test train never enters a test branch. The timeout prints a named FAIL line and returns a refusal within the bound plus ten seconds. Apply the same bound independently to each test-bearing ref. See Q2 for the budget and timing boundary.

## Reuse

- R1. Serves B1. Use the first item's public scrub worktree selector and the public NUL-safe `rust/worker-core/src/git.rs::git_bytes` for Git selection where suitable.
- R2. Serves B2. Use public `rust/worker-core/src/stall/deadline.rs::status_until_with` (re-exported at `rust/worker-core/src/stall.rs:23`) and the underlying existing process ownership and cancellation behavior, including Windows handling. Reuse public `rust/worker-core/src/cargo_bin.rs::path_with_cargo` for preparing the child PATH and the existing hook refusal record at `tools/hooks/pre-push:345`. Use the pushed fixture patterns from `rust/pg-policy/tests/pushed_tree.rs:72` and a local bare remote.

## Questions

- Q1. Where should the old nonignored untracked check run after D-5832? Default: explicit worktree scans only, with Git-ignored untracked files excluded. Alternative: add a separate manual worktree audit command that includes nonignored untracked files, leaving existing manual tracked-only semantics available. Both keep actual pushes committed-only.
- Q2. How should the five-minute hook acceptance constrain tests? Default: a 240-second wall budget on each hook-launched test-bearing preflight, with cleanup finishing within ten extra seconds and the loaded-host witness verifying the five-minute whole-hook result. Alternative: keep the existing load-scaled tests on a dedicated check host and have push require their exact-head proof within five minutes. The alternative changes push admission and needs an operator ruling. The test case injects a short fixture deadline through the Rust test seam.
- Q3. If the historical lane is unavailable or routes through today's no-test lane door, which live evidence should replace it? Default: the installed hook on a fixture preserving its original test-bearing behavior, alongside a current no-test lane run. Alternative: a permitted exact-ref replay of the historical lane with independently confirmed test-bearing routing.

## Tests

- X1. E1, new. cargo target public_scrub_worktree::ignores_cache_and_checks_untracked_files. Asserts B1's worktree mode. New file `rust/pg-policy/tests/public_scrub_worktree.rs`. A git-ignored cache with seeded text passes, the equivalent untracked nonignored file fails, and a tracked file matching the ignore pattern is still scanned. Compare with committed mode on the same checkout.
- X2. E2, new. cargo target push_test_bound::hook_times_out_named_stage_and_reaps_children. Asserts B2's installed-hook path. New file `rust/pg-policy/tests/push_test_bound.rs`. Drive a sleeping test and descendant with a local bare remote and short test deadline. Check the named failure, elapsed upper bound, reaping and temporary checkout cleanup. Exercise the same bounded launch on an additional test-bearing ref.
- X3. E2, new. cargo target push_test_bound::hook_skips_tests_after_scrub_failure. Asserts B2's early refusal. New file `rust/pg-policy/tests/push_test_bound.rs`. An outgoing committed scrub hit refuses before a test sentinel writes. A clean lane and train retain their existing no-test routing.
- X4. E2, new. cargo target push_test_bound::hook_discovers_cargo_or_refuses_before_tests. Asserts B2's Cargo handling. New file `rust/pg-policy/tests/push_test_bound.rs`. With a non-login PATH verify discovery from the fixture user Cargo directory. With neither path available, verify the named Cargo refusal and no test launch. A no-Cargo check plan stays usable.

On landing, existing scan evidence stays readable, in-flight pushes finish under their current hook, installed units adopt the bounded adapter at normal rollout, and open PRs get the bound on their next applicable push.

## Non-goals

- Scanning untracked files during publication, adding a second scrub or timeout implementation, changing receipt rules or remote skip policy, and extending the hook deadline into ordinary standalone fast checks.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Worktree scans skip ignored untracked paths and fail on matching tracked or nonignored paths. | X1 |
| B2 | E2 | The test-bearing launch ends within its bound, scrub failure skips tests, and missing Cargo gives an immediate named failure. | X2 X3 X4 |

At the shared checkpoint, run the card commands serially after the email scrub item's E6 wiring compiles. Require all four named tests and the preceding item's X12 to pass. The authorized loaded-host run ends with exit zero or a named refusal in under five minutes. Require green CI and a non-writer seat ACCEPT before landing.
