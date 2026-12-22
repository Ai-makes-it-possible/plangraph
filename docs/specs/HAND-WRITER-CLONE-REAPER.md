# Reap finished hand-writer clones

plan_source: batch b4r-1093, D-7318 and the Round 5 safety pass in D-7336
base commit: a1261dee0b455560305f7285e19146c4c019211d
card SHA-256: 974fb1b82b20a390a941c8c42b90c3f2098120db50d1c8208be0dc43304ee17a
tree SHA-256: 90c3d6124695ba0bae8b324beeff08ac5208dedd61bd5fa3047809e6a4576d1a
evidence_after_deploy: Verify a journal summary on each configured Linux host and compare work-mount free bytes before and after the timer.

## Objective

Automatically reclaim finished hand-writer checkouts from configured host roots. The D-7318 incident recorded 82 clones consuming about 1.4 TB, a 9.76% free-space refusal and 96 GB recovered by hand (plangraph:HOST-CODE-SYNC).

## Decision sources

- The timer and host-sync read the same optional systemd environment file, with a path list in `PLANGRAPH_HAND_WRITER_ROOTS` using the platform separator already used for mount lists. Only direct descendants of canonical absolute roots are candidates. Reject symlinks, mount crossings and non-clones. [deploy/systemd/pg-worktree-sweep.service:5–6; rust/worker-core/src/work_disks.rs::configured_list; rust/worker-core/src/reap_journal.rs::check_mounts_below]
- Read the symbolic branch and the origin repository's same-repository pull rows. An open pull wins over any closed row. A completed pull is MERGED or CLOSED. Detached or unborn HEAD, missing origin, and local-path origin are per-clone skips. An unavailable branch or PR probe fails the scheduled pass. Confirm that commits held by HEAD, all local refs and reflogs are reachable from currently advertised origin refs that can be resolved locally. [rust/worker-core/src/sweep_facts.rs::pull_inventory; rust/worker-core/src/reaper/hand_writer.rs::published]
- After direct-child discovery and terminal PR evidence, verify project protection, source cleanliness, publication and idle processes in order for each source or cache. Measure after these gates. PR and publication checks are shared across the initial checks of a clone's targets, with fresh evidence at each removal. [rust/worker-core/src/reaper/hand_writer.rs::CloneProof]
- Read the site project list from `protected-projects.json`. An explicit empty JSON array selects the built-in names alone. Refuse a protected configured root, project ancestor or nested directory, a nested repository, or a reserved project substring. An ordinary file can share an exact configured project name. Site-wide protection of enclosing projects also applies when a cleanup root is inside one. [rust/worker-core/src/cleanup_policy.rs::Policy; rust/worker-core/src/reaper/automatic.rs::Cleanup::walk]
- Require clean status and publication for both source and caches. Status includes ignored and untracked files. It allows the standard Cargo caches only with a valid tag and Git evidence that the contents are ignored and untracked. A retained cache also retains its enclosing clone. [rust/worker-core/src/sweep_facts.rs::checkout_status; rust/worker-core/src/main_target_git.rs::ignored_target; rust/worker-core/src/shared_target.rs::CACHEDIR_SIGNATURE]
- Check pins, live runs and user units and require a complete process inventory covering cwd, open descriptors and explicit Cargo targets. Errors and empty process inventories keep the candidate. [rust/worker-core/src/disk_hygiene.rs::Guards; rust/worker-core/src/disk_runtime_inventory.rs::hygiene_references]

## State and ownership

Use one nonblocking state lock across automatic passes and the builder lease for in-checkout targets when present. Recheck directory identity, process references, PR, policy, status, publication, branch and HEAD at the unlink boundary. The cleanup journal records applied removals. A pass reports proposed removals, applied removals, kept reasons, and estimated reclaimed bytes in one JSON line. Unavailable safety authority fails the scheduled command. Missing or protected roots, exhausted budgets and lock contention are skips. [rust/worker-core/src/cargo_cache.rs::try_mounted_lease; rust/worker-core/src/cargo_pool_trim.rs::remove_guarded_if; rust/worker-core/src/cleanup_policy.rs::remove]

## Call paths

The timer invokes `pg-worktree-sweep --reap-hand-writers` as a service pre-start command. A pre-start authority failure stops the worktree approval report for that run. Scheduled and targets-only hand-writer passes start in report-only mode. The operator reviews the first pass on each host and sets `PLANGRAPH_HAND_WRITER_APPLY=1` to enable deletion. [deploy/systemd/pg-worktree-sweep.service; deploy/systemd/hand-writer-reaper.env.example; rust/worker-core/src/bin/pg-worktree-sweep.rs::run]

## Reuse

Both modes share the sweep's GitHub pull reader, the lane cleanup Git URL parser, and the automatic reaper's path, process, lease and journal gates. Resolve relative local origins from the clone. Host-sync keeps its terminal-run cache pass and adds the hand-writer cache pass under the same lock. [rust/worker-core/src/sweep_facts.rs::pull_inventory; rust/worker-core/src/lane_repo.rs::parse_at; rust/worker-core/src/reaper/automatic.rs::Cleanup; rust/worker-core/src/reaper/finished_targets.rs::reap_finished_targets]

## Tests

- `hand_writer_reaps_finished_clones_and_preserves_source_with_work` drives the shared pass with local Git remotes and controlled pull and process evidence. It checks merged, closed, open, dirty, unpushed and remote-ref cases and retained tracked targets.
- `hand_writer_preserves_active_and_protected_paths` covers live process references and symlink boundaries. `hand_writer_fails_closed_without_authority` covers missing pull, publication and process evidence. The protected-descendant fixture distinguishes directories from artifacts with the same configured name.
- `hand_writer_rechecks_publication_and_pr_at_unlink` covers reopened pulls and remote or local ref changes. `hand_writer_targets_only_checks_pr_at_unlink` exercises reopened pulls in cache-only mode shared with host-sync.
- The gate fixtures exercise PR reader errors and empty rows, absent and invalid project config, invalid status and ignored or untracked changes, empty and failed remote advertisements, and empty and failed process inventories.
- The report-only fixture verifies that source, cache and journal paths stay in place. Scheduled tests cover JSON mode, pre-start ordering and the difference between lock contention and unavailable authority.
- Local Git fixtures exercise clone-local skips and keep clean clones with history held only by notes, replace, custom or tracking refs or by the reflog. The scheduled CLI test verifies a failed branch probe produces a report error and a nonzero exit.
- The reaper fixtures distinguish hosted scp, HTTPS and SSH origins from file URLs, absolute and relative paths, and Windows drive paths. They also exercise unborn HEAD on older Git, the default site policy path, and a clone that vanishes before measurement.

## Non-goals

The existing approval-based linked-worktree, quarantine and remote-branch workflows retain their scope. Deployment and changes to untracked host-local scripts require host access. [rust/worker-core/src/reaper.rs::run; deploy/systemd/pg-worktree-sweep.timer:1–8]

## Acceptance

Run the card check and verify the Rust fixture summaries and kept-path reasons. The deploy observation uses the existing timer journal. [deploy/systemd/pg-worktree-sweep.timer:4–6]

## Workstation follow-up at 8dd021459

D-7353 separates ownership of source removal from ordinary cache hygiene.
Disk hygiene discovers only `rust/target` beneath direct standalone
checkouts of configured hand-writer roots. The candidate uses the checkout
as its process and pin scope, validates that Git ignores the entire tagged
target, and uses the normal lease, mount and age checks. After six idle
hours the cache is eligible in periodic maintenance, or after 30 idle
minutes under pressure. Neither pull state nor publication is needed to
prove this cache rebuildable. The scheduled source reaper retains the
terminal-PR, publication and operator-apply requirements above.

Test through the disk-hygiene invocation with a busy sibling, a fresh target
and an idle target. Include a planted idle target in the workstation drill.
