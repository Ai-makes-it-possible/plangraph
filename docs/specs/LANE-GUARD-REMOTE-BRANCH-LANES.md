# LANE-GUARD-REMOTE-BRANCH-LANES

- plan_source. `plangraph:LANE-GUARD-REMOTE-BRANCH-LANES`, D-6826. SHA-256 05398068596bb41dcbec2e13f60270c244c24238e688e58df848bb1e54fcb4b9 (item block of the spec brief).
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. 3df102220ad0b4a4005524dfe56f8fec973c53185cb67627cb6e94ae8135b98f
- tree SHA-256. 7d010d3c74714eb5d951d10246e207db1dcd210b740dd5644ccb177faced51ab
- evidence_after_deploy. After the spawner restart, a writer launch for a key whose slug an unmerged remote branch carries is refused with `lane_collision` and the branch name.

## Dispatch prerequisites

- Held at dispatch false

## Objective

A writer launch is also refused when an unmerged remote branch carries the slug of one of its keys as whole tokens. The guard for live runs and for Keeper lanes stands (`rust/pg-spawnd/src/lane_guard.rs`, `lane_keeper.rs`); only the branch arm is missing.

## Decision sources

- Decided: the slug of a key is its id part after the project prefix. Slug and branch name are lowercased and split on `/ - _ . :`. A branch holds the key when the slug tokens are one contiguous run of its tokens. `fix` does not match `fixture`. The remote name is removed first, so `demo:ORIGIN` does not match every `origin/` branch.
- Decided: the branches are `git -C REPO for-each-ref --no-merged=origin/main --format=%(refname) refs/remotes`, without `HEAD`. Every remote branch counts, not only `lane/`. The command has a limit of 10 seconds. When it cannot run or fails, there are no branch lanes: run records stay the authority.
- Decided: nothing is fetched. The refs are as old as the last fetch of the checkout.
- Decided: the launch's own branches never hold: the branch checked out in the launch repository, and the branch of the card's `push_ref`. Without the second rule the feeder could not restart a writer on its own lane branch.
- Decided: a branch lane has source `branch` and the branch name. It refuses as a run lane does: `lane_override_reason` does not lift it. The way out is to merge or delete the branch, and the message says so.
- Decided: it applies to native and fleet writers, because both go through `check_writer_lanes`. A launch without a repository has no branch lanes.

## State and ownership

- The guard reads Git refs and writes nothing. Nothing is reserved and no lock is added: the scan runs before the run is registered, and there is no admission lock on `main`.
- `admit_launch` has no production caller and keeps its behaviour, without branch lanes.

## Call paths

- E1. `lane_admit::admit_with` passes the card's `push_ref` to `lane_launch::check_writer_lanes`, which gives `Observed` the repository and the own branches. `Observed::lanes` adds the branch lanes to the run lanes, and `refuse_held` refuses as today.
- E2. `session/external_run.rs` calls the same function for a fleet writer, with no `push_ref`.

## Reuse

- `lane_guard::{Lane, LaneSource, refuse_held}`.
- `lane_keeper::current_branch`, made visible in the crate.
- `pg_worker_core::host_command::capture_with_environment` for the bounded Git call.

## Non-goals

- A reservation ledger (LANE-GUARD-RESERVATION-LEDGER).
- A change of the Keeper lane check or of its override.
- Deleting or fetching branches.

## Live step

After the merge the spawner MCP service is restarted with the new binary. No data migration. The changelog fragment says this.

## Tests

X1 to X5 in the new `rust/pg-spawnd/src/lane_guard_branch_tests.rs` with a real Git repository and remote refs, included from `lane_guard.rs` as `mod branch_tests`. X6 in `rust/pg-spawnd/src/lane_admit_tests.rs`. All fail today: no branch is read.

- X1. E1, changed. cargo target pg-spawnd::lane_guard::branch_tests::unmerged_remote_lane_branches_hold_the_key_slug. Asserts B1's refusal for an unmerged branch and none after it is merged into `origin/main`.
- X2. E1, changed. cargo target pg-spawnd::lane_guard::branch_tests::branch_slug_matches_whole_tokens_only. Asserts B2's cases, `fix` against `fixture` included.
- X3. E1, changed. cargo target pg-spawnd::lane_guard::branch_tests::the_remote_name_is_not_part_of_a_branch_slug. Asserts B3's case.
- X4. E1, changed. cargo target pg-spawnd::lane_guard::branch_tests::a_branch_holds_a_key_with_a_second_colon_by_all_its_id_tokens. Asserts B4's rule.
- X5. E2, changed. cargo target pg-spawnd::lane_guard::branch_tests::the_own_branch_and_an_unlistable_repository_hold_nothing. Asserts B5's rule in a fixture where a foreign unmerged branch carries the slug: a launch with no `push_ref` (the fleet writer) is refused, then admitted once that branch is checked out in the launch repository; a folder that is not a repository admits.
- X6. E1, changed. cargo target pg-spawnd::lane_admit::tests::the_push_ref_branch_does_not_refuse_its_own_launch. Asserts B6's admission with `push_ref` and the refusal without it.

## Acceptance

Commands: `cargo test --offline --locked --manifest-path rust/Cargo.toml -p pg-spawnd --lib -- lane_guard` for X1 to X5, and the same with `--bin pg-spawnd -- lane_admit` for X6.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A key with an unmerged remote branch is refused, a merged branch does not hold. | X1 |
| B2 | E1 | Only whole tokens in one run match. | X2 |
| B3 | E1 | The remote name never matches. | X3 |
| B4 | E1 | All id tokens of a key with a second colon are needed. | X4 |
| B5 | E2 | The own branch and an unreadable repository refuse nothing. | X5 |
| B6 | E1 | A restart on the lane branch of the card is admitted. | X6 |
| B7 | E1 | The live spawner refuses such a launch. | judged: needs the restarted service / a launch for a key with a test branch is refused with `lane_collision` and the branch name / the refusal text of `plangraph_agent_spawn` |
