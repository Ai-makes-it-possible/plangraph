# pg-reap: report-only worktree policy (slice 1)
Run `cd rust && cargo run -p pg-reap -- report < repositories.json`.
Input: JSON array of `{repo, porcelain, facts}`; one complete `git worktree list --porcelain` per repo, facts keyed by decoded path.
Report tests buffer requests before writing stdin, avoiding a broken-pipe race when invalid facts are rejected early.
Required facts: `idle_hours` (nonnegative integer), booleans `clean`, `merged_into_main`, `pushed`, `failed`, `has_claim`, `live_run`, `open_pr`, `in_use_by_process`, `in_use_by_unit`, `is_clone_path`.
Flags cover branch and path; callers provide facts, not live lookups. `merged_into_main` means **all** commits reachable from HEAD are merged into main; `pushed` means **all** are present on a remote, including detached HEADs. `failed` records a failed attempt. Unknown/incomplete fields fail, including missing push state.
Pure `classify` reason precedence: clone/process/unit/claim/run/PR protections, another worktree on the branch (both protected), bare/locked/prunable, main worktree, unmerged commits, unpushed commits, then age. Bare beats locked, locked beats prunable regardless of field order. The first porcelain entry intrinsically identifies the main worktree; sorting never loses this protection.
**In the report and the merged sweep, unmerged or unpushed commits are never eligible, at any age, clean or dirty.** The one exception is the approved reaper's abandoned head below, which needs a commit on a remote and an approval. Otherwise only merged-and-pushed worktrees can be eligible: clean at 24 h; dirty at 168 h with `needs_backup=true`. This supersedes the earlier unmerged-clean 72 h and dirty-regardless-of-merge eligibility rules; backup is not a waiver for commit safety.
Pure `state` labels clone/active/duplicate-branch/bare/locked/prunable/main paths `live`; otherwise merged paths `merged`, failed attempts `failed`, unmerged idle paths at 72 h `abandoned`, and younger paths `live`, in that order. These lifecycle labels do not grant eligibility: failed/abandoned paths with unmerged commits stay protected.
TSV columns: `repo path branch state status reason needs_backup`, sorted by raw repo/path; detached/bare branch is `-` (detached HEADs do not share a branch).
Backslashes/tabs/LF/CR are escaped. Missing facts label `live` and protect. Empty/blank or malformed porcelain, duplicate repos, duplicate decoded paths (within or across repos), and facts keys absent from their own repo inventory all fail without partial TSV. Foreign facts cannot stand in for missing facts.
Only stdin/stdout/stderr I/O: no git invocation, worktree access, moves, removals or locks. Eligibility is not approval.
The live adapter below shares the commit and protection policy. The approved reaper adds quarantine, a seven-day retention period and a separate deletion plan.
Test: `cargo test -p pg-reap` (hermetic boundary/protection/parser tests and stable report in a read-only temp directory).

## Live merged-worktree sweep

`pg-worktree-sweep --report-claude-jobs "$HOME/.claude/jobs"` lists stale Claude
job directories and their sizes in JSON. A candidate needs a valid `done`
record with an offset-aware `updatedAt` and no newer filesystem writes in
the last seven days. The command only reports candidates.

User units protect the worktrees they run from. The sweep reads every file and drop-in under
`$XDG_CONFIG_HOME/systemd/user` (or `~/.config/systemd/user`) and every link target, splits each
word of each value on whitespace, quotes and `; & | ( ) < > = , :` and refuses a worktree that is,
or contains, any absolute path those pieces (or a whole word with spaces) name, printing
`named by user unit <unit>`. Protection over-approximates: shell scripts, comments and redirections
are not parsed, so their paths protect too. `pg-disk-hygiene` keeps those worktrees' caches.
`pg-worktree-sweep --check-units` lists each unit whose worktree is missing
(`unit-worktree-missing <unit>: <path>`, exit 1), but only for whole words that start with `/` and
hold no whitespace or `; & | ( ) < >`, and for the literal value of a path-valued field
(`WorkingDirectory`, `*Path`, `*Directory`, ...); a worktree root is `*worktrees/<name>` or
`runs/<run>/worktree`. Shell text never reaches the report. An unreadable unit directory protects
every worktree.

A pin is not a run: `live-run` means an unfinished run record (or one with survivors) holds a
checkout, `cwd` or worktree attempt at or inside the tree; a run recorded only in an ancestor
directory owns nothing below it. Pinned trees and the reserved `plangraph-md-sync` / `live-*` names
report `pinned`; `facts` without `pinned` mean false. Both protect. The approved reaper still refuses
a move under an ancestor run (`original path is in use`), as does cache deletion.

`pg-worktree-sweep --repo REPO --root WORKTREES --pins PINS.json` defaults to dry
run. Repeat `--root` for each worktree root, including the state `runs` directory.
`--apply` removes only clean merged candidates using the shared pg-reap protection
and commit policy. `--idle-minutes` defaults to 60 and replaces the pure report's
24-hour clean threshold; the dirty backup rule is never applied. It refreshes origin,
collects `git worktree list --porcelain`, checks all commits against origin/main
(including nested batch merge parents), verifies remote containment and clean
status including ignored files, and measures idle time from the newest worktree
Git HEAD/index mtime. A missing index is permitted; missing HEAD fails closed.

Each candidate refreshes the inventory and reads pinned paths, active run records,
process cwds from `/proc`, user service WorkingDirectory (loaded and installed
units), GitHub PR state via `gh`, and keeper claims via a reader. Set
`PG_SWEEP_CLAIMS_READER` or `--claims-reader` to a trusted shell command which performs a
fresh authoritative keeper read and prints exactly
`{"paths":["/absolute/claimed/tree"],"branches":["refs/heads/topic"]}`. It must exit
nonzero on unavailable/incomplete authority. Branches may also be short names.
The reader receives no arguments and must cover every keeper project using the
host. Missing readers, failed readers and malformed protection data protect the
candidate. This contract supports existing host-specific keeper readers without
assuming a keeper schema or treating a stale snapshot as current authority.
`gh` must be authenticated for the repository. Truncated PR inventories protect.

Main and clone paths, locked trees, active claims/runs, open PRs, process/unit
working directories, duplicate branch checkouts, `plangraph-md-sync`, and keeper
`live-*` paths survive. Symlinked trees are protected. Unmerged or unpushed commits
survive regardless of age. Detached trees use the same containment and protection checks. Run trees additionally
require a readable terminal record (native statuses and verified legacy aliases
are listed below); nonterminal and unknown statuses protect.

Before any apply deletion, a private, synced
`~/.local/state/plangraph/sweep/<timestamp>.tsv` records repo, path, branch, SHA and
PR. TSV escapes backslash/tab/CR/LF. Removal uses `git worktree remove` without
force, followed by SHA-conditional local-ref deletion. The restore record remains
if a later command fails. Per-tree errors protect/skip that tree and are printed.
Restore with `git branch SHORT_BRANCH SHA` (strip `refs/heads/` from the stored
branch), then `git worktree add PATH SHORT_BRANCH`. For detached rows (branch
`-`), restore with `git worktree add --detach PATH SHA`.

`--delete-remote` additionally requires `--apply`, a MERGED PR matching the exact
recorded SHA, and a remote SHA lease. The timer never passes it. A missing PR does
not relax ancestry or push safety. `--apply --dry-run` is a refusal.

The `pg-worktree-sweep.timer` runs the approved reaper in report mode daily. Disk checks stay
on their 30-minute timer. Install both sweep units and both binaries. See
`deploy/systemd/disk-hygiene.env.example` for all four roots, pins, and the
claims-reader settings (`PG_SWEEP_CLAIMS_READER`, `PG_URL`, `PG_TOKEN_FILE`).
Per host, the operator mints an unscoped read-only `sweep` principal
(`pg admin add-principal <name> --role sweep`, reads claims, runs and PR links
only; all writes return `403`) into a mode-0600 `~/.config/plangraph/sweep.token`
file. When that token file exists, `deploy/bootstrap.sh` creates
`~/.config/plangraph/disk-hygiene.env` from `deploy/systemd/disk-hygiene.env.example`
and an empty `~/.config/plangraph/pins.json` (`[]`) if missing. Set
`PG_SWEEP_CLAIMS_READER="PYTHONPATH=/path/to/plangraph/src /path/to/plangraph/.venv/bin/python3 -m plangraph.keeper.cli sweep-claims"` with `PG_URL` and `PG_TOKEN_FILE`
configured for that unscoped `sweep` (or `router`) token. This verb reads every project directly
from keeper, refuses unknown/truncated open lanes and changing snapshots, and
never falls back to a local copy. The reader setting is a trusted shell invocation.

`merge_batch.py land` invokes one `--apply --delete-remote --include-merged` sweep for exact
`--target PATH:refs/heads/BRANCH:SHA` tuples taken from batch state and the matching
local inventory. The same pass checks other idle worktrees under the scanned roots
with the usual live protections and restore records. Only exact landed targets
can trigger remote deletion. Explicit
`--remote-target BRANCH:SHA` entries also clean branches without local trees and
batch-closed PRs, after fresh claims/PR checks and origin/main containment. Each
remote deletion writes and syncs a restore row and uses
`--force-with-lease=refs/heads/BRANCH:SHA`; an advanced remote branch survives.
Restore remote rows (path `-`) with `git push origin SHA:refs/heads/BRANCH`.
Cleanup errors are printed without failing land. Missing authorities protect. Configure and inspect a dry run
before enabling. Repository validation does not install timers or clean live host
trees. Keep build/start scheduling quiescent during host maintenance; the separate
spawner admission gate owns concurrent start prevention.

Run status authority includes the operator's native statuses: completed,
failed, timed_out, cancelled, refused, stalled. Known legacy terminal aliases
(timeout, dry_run, killed, succeeded, skipped, terminated_after_answer) use the
same guards. Native `state/runs/<run>/worktree` and legacy
`state/worktrees/attempt-*` roots are added automatically. A legacy tree must
match checkout/cwd/run_worktree/worktree_attempts metadata in a terminal record;
unmatched trees, unknown statuses and surviving processes protect.
Missing optional roots are reported and skipped; other root errors abort safely.
Detached PR protection enumerates every open PR (truncation protects), then matches
its exact head SHA. Protected branch names survive both remote deletion modes.
Every remote deletion also has a branch-only TSV row (path `-`); restore any
remote with `git push origin SHA:refs/heads/BRANCH`.

The reader's local metadata binding uses keeper `show.run_ids` and the real local
spawner records, not an assumed extra keeper response field. Its `--state DIR`
can select another local state root. A completed writer's paths remain claimed
while its keeper item is in review. Unresolved active claims refuse the reader.
Keeper `show` bypasses the ref-list cache for fresh open-lane reads.

Empty path arguments (including unset systemd root variables) refuse the whole
sweep rather than interpreting them as the current directory. The sweep exports
its canonical `--state` as `PG_SWEEP_STATE` to the claims reader, so local run
metadata follows the same state root. A reader's explicit `--state` overrides it.

## Approved host reaping

Run `pg-worktree-sweep --reap --repo REPO --root WORKTREES --pins PINS.json`
with the same roots, state and keeper reader as the service. Repeat
`--job-parent DIR` for explicitly approved job locations outside the ordinary
roots. The reaper considers only worktrees registered to `--repo` and applies
the same approval and quarantine workflow to each location. It prints reasons
for protected paths and one JSON row for each worktree or run directory eligible
for quarantine or deletion. Worktrees need over seven days of idle time, clean
status including ignored files, and commits present on origin/main. Run
directories need a terminal record owning the native checkout, a final head
present on origin/main, seven days of idle time, and no remaining checkout.
The site project protection list applies to the current path, the original
path saved in quarantine and the owning repository. Directories with nested
checkouts, symlinks or mounts stay protected. Main and
push clones stay protected. Cargo target roots are listed for disk hygiene.

Send the desired JSON rows to routing for approval. Save the approved rows,
one per line, and repeat the command with `--approval D-NUMBER --plan FILE`.
The approval ID is recorded as supplied by routing. Every row must still
match the live report. Reports use one snapshot of keeper claims, run pins,
processes and user units, one open PR inventory for all detached heads, and
one PR query per named branch. Before an approved mutation the reaper reloads
that evidence and rechecks run ownership. Worktree mutations and run directory
moves hold the creation lock. Run directory deletion uses the applicable
writer locks without blocking new worktree creation. The reaper also takes the
legacy attempt root lock for legacy paths.
A missing inventory source protects the path. On Linux the unprivileged
inventory keeps readable working directories, executables, open and mapped
files, and Cargo target allocations. It reports unreadable processes by PID
and name when available and continues inspecting the remaining processes.

The approved quarantine step records the move in a private receipt under
`STATE/reap-quarantine` and preserves local and remote refs. The source and
quarantine must share a filesystem. After seven days, request approval for
the new deletion rows and apply that list under a new approval: the ID that
moved a worktree does not delete it. `STATE/reap.ndjson` records the
approval, original path, quarantine path and logical bytes for each deletion.
The common `STATE/cleanup.ndjson` filesystem journal records those removals
with their paths, repositories, rules and timestamps.
A move interrupted before the retention timestamp is recorded stays in
quarantine for manual inspection. The timer reports quarantine candidates for approval.

### Abandoned heads

A worktree whose head is not merged into main is eligible only when all of these
hold, and its row carries the reason `abandoned-clean-older-than-7d`:

- The work was given up: a closed pull request of the branch has exactly this
  head, or every run record that names the checkout ended `failed` or
  `cancelled`. Age alone is no proof, and an unreadable record counts as none.
  A finished pull request from a fork is not this branch's pull request.
- The commit is on a remote, the checkout is clean including ignored files, and
  it has been idle for more than seven days.
- No live protection applies (claim, live run, process, unit, pin, lock), no
  pull request is open on the branch, and no open pull request, from a branch
  here or in a fork, contains this head. A head that is missing here is fetched
  by its ID, once in a run; if it still cannot be read, the checkout stays.

The approval names the row, so a routing decision covers each abandoned head.
Before the move the reaper creates `refs/archive/wt/<head>`, which keeps the
commit reachable in the repository. An existing ref is accepted only when it is a
direct ref at that head. The second approval deletes the quarantined checkout
only while the ref holds; a missing, indirect or different ref keeps it.

Before deleting an approved quarantined worktree, the reaper verifies the
recorded Git commit and object database. The check has a 30-second operation
cap. A failed check retains the checkout and its quarantine receipt.

The run-directory walk protects nested directories named for protected
projects, including folders that contain project data without Git metadata.
This check covers planning and the final inspection before mutation.

After Git object verification, approved worktree deletion refreshes process,
unit, claim, and pull-request evidence and checks the checkout again. A
consumer that appears during verification keeps the quarantined worktree.

## Scheduled hand-writer cleanup

The scheduled pass considers three kinds of removal in a writer clone:

- Cargo output at `target`, `rust/target`, or `rust/worker/target` in a standalone
  clone with a hosted origin. Git must ignore the whole directory, and
  `CACHEDIR.TAG` must contain Cargo's marker. The output's own files and
  directories must have been untouched for six hours, or two hours during a
  sampled hold at or below `PG_DISK_HOLD_GIB`. Age uses each entry's later mtime
  or ctime, so an archive restored with old mtimes still gets an idle window.
  Local changes and commits elsewhere in the clone can coexist with idle output.
- Git-ignored `node_modules` and Cargo output when the process reader uses
  version 1. These use the checkout-wide rules. The clone must be clean and
  published, with no processes working in it and no held Cargo cache locks.
  The idle windows are two hours, six hours for a finished clone, and
  15 minutes during a sampled hold. The clone's age is checked again at removal.
  A failed pull lookup or an invalid drive size keeps the output.
- The clone itself: it additionally needs a finished pull request (below), no
  ignored file beside build output and 48 hours without a change.

A kept path is listed with its reason, for example `changed too recently`,
`dirty checkout`, `unpushed commits`, `in use by a live process` or
`Cargo target is leased`. The cache-only pass of `host-sync` takes Cargo targets
of finished clones with the same six-hour and 15-minute ages.

On Linux, the [work places setup component](setup-components.md#work-places)
sets `PLANGRAPH_HAND_WRITER_ROOTS` in `plangraph/hand-writer-reaper.env` from the
site's hand-writer root. An existing list of canonical absolute directories
is kept. Each root contains the writer clones as
immediate children. With the setting absent, the scheduled pass has no candidates.
An unreadable or malformed settings file stops the scheduled hand-writer pass
and the disk hygiene apply or preview pass. Host-sync can still reclaim
independently verified run caches.
See [the environment example](../deploy/systemd/hand-writer-reaper.env.example).
The timer runs `pg-worktree-sweep --reap-hand-writers` before the worktree
approval report. Unavailable hand-writer safety evidence fails this pre-start
command and stops the approval report for that timer run. The scheduled Cargo
check requires a nonempty inventory read to completion. A working directory,
open file, or path argument from any readable process protects the output it
names. The reader resolves relative arguments from the process's working directory,
translates mount aliases in any namespace, and reports distinct existing paths
within the configured writer roots. An argument naming output at its vacant
original path remains evidence during the parked check. Arguments containing
`..` protect both their lexical and filesystem destinations. An unresolved
`..` argument keeps the output. If the argument reply would exceed 1 MiB, an
overflow flag keeps Cargo output and the timer still writes its report. The
checkout-wide checks continue for ignored `node_modules` and finished clones.
The report's `unreadable_own_processes` counts unreadable tasks excluding those known to
belong to another account. Other cleanup in the pass uses the checkout-wide
process rules, including the existing exemptions for session helpers.

Pins, referring user units, protected projects, and local origins keep Cargo
output. The reaper holds existing Plangraph and Cargo build locks through
removal. The reaper refreshes pin, run, and unit ownership before it atomically
moves output into private checkout-local recovery state. It rechecks Git and
process evidence after parking, then refreshes ownership once more before
deletion. A denied removal restores intact output when the old name is free.
On restart, the preview omits intact parked Cargo output from removals, and an
applied pass restores it to its free original name. If that name is occupied,
the pass keeps the parked directory and reports its location and size. The
receipt records the start of deletion before contents are
unlinked. That receipt can resume Cargo deletion even after the marker is gone.
Disk-hygiene passes also keep intact parked Cargo output when the original name is occupied.
An unreadable Cargo candidate fails the pass after other clones are considered.
The pass skips a Cargo candidate when a metadata probe, directory open, or
directory iteration reports a missing path. An interrupted walk cannot authorize
removal.
A regular file at an intermediate Cargo path leaves that candidate absent.
Recovery applies the current protection globs to each parked
descendant at its original path. A match leaves the output intact or parked.
The same identity-checked rename and descriptor-relative deletion primitives
also serve the per-drive cleanup of configured Cargo targets.
Links inside an approved tree are unlinked in place. A symlink at the output
directory or on the way to it, a mount boundary, or foreign ownership keeps the
output.

Hand-writer cleanup starts in report-only mode for the scheduled reaper,
the host-sync cache pass, and the disk-pressure hygiene pass.
Inspect `kept_counts` and `top_by_size` in the journal after the first pass on
each host. The journal lists up to ten of the largest eligible paths by
estimated reclaimable bytes. The scheduled command's `would_remove` list
prints every proposed path as `would remove PATH bytes=N`. Mixed host-sync
passes sample up to ten outcomes per action mode. The complete
list, including nested paths, is replaced atomically in the private
`hand-writer-reap.json` file under the spawner state directory.
Host-sync writes its separate complete cache report to `host-sync-reap.json`
in the same directory. The journal's `report_only` and the receipt's
`dry_run` describe the hand-writer gate. Host-sync can still remove
verified terminal-run caches and report the bytes they freed. Unreadable or
malformed hand-writer settings skip hand-writer cleanup. The cache receipt
records the fault alongside the verified run-cache results.
If either reaper cannot publish its receipt, the journal includes the
publication error alongside any cleanup error.
Set `PLANGRAPH_HAND_WRITER_APPLY=1` in the environment file to enable
deletion on that host. Report-only mode leaves the proposed hand-writer paths
in place.

To remove a clone, or a cache in the `host-sync` pass, a feature branch requires
a merged or closed PR without an open PR. A branch
that matches the default branch advertised by its hosted origin can pass
without a PR. Both routes require the site project policy, a clean checkout,
published commits, and complete idle-process evidence. The default branch also
requires an empty stash and a checkout free of linked worktrees and live run
references. Install `plangraph/protected-projects.json` in the user
configuration directory. Use `[]` to opt into the built-in project names alone.
The site policy covers the configured root, protected project ancestors and
nested directories. A regular file can share an exact configured project name.
The reserved default substrings protect paths that contain them.

The clean checkout check includes untracked files, and, for a clone removal or
the `host-sync` pass, ignored files. An unreadable
status keeps the checkout with reason `status_unreadable` and the pass continues.
The reaper reports nested Git checkouts and independently checks every one
before removing an enclosing clone. An ignored nested checkout can pass after
those checks. Cargo cache removal still requires a wholly ignored target marked
with `CACHEDIR.TAG` at `target`, `rust/target`, or `rust/worker/target`.
Commits held by HEAD, any local ref
or a reflog must be reachable from currently advertised origin refs. An unborn
HEAD, a missing origin or a local-path origin keeps that clone and lets the
pass continue. Local origins include relative paths resolved from the checkout,
absolute paths, file URLs, and drive paths. Hosted origins use the same Git URL
parser as lane cleanup. A failed branch probe fails the scheduled command.
The pass refreshes process references and
checks the PR, project policy, clean status, publication, branch and HEAD at
unlink. A kept cache also keeps its enclosing clone. The host-sync pass
considers only the caches.

### Hand-writer target hygiene

The Linux hygiene pass uses its own host release switch and first-pass preview.
See [host tools](host-tools.md#host-deletion-release).

`pg-disk-hygiene --apply` uses the same configured roots for rebuildable
`rust/target` and `node_modules` directories on each device below its cleanup
floor. It verifies the Cargo cache tag and Git's ignored, untracked status for
the output. It checks processes, pins and runs across the checkout and honors
existing Cargo leases. The newest modification inside the output must be more
than two hours old, or more than 15 minutes old at or below the device's hold line.
On a healthy device the pass keeps the output and uses a 24-hour idle boundary
for its diagnostics.
The pass keeps the checkout, including local edits and unpublished commits.
A probe that runs out of time keeps the target as `run_budget`.
Hygiene samples each configured filesystem even when it has no eligible output.
See [device reporting](operations/worker-disks.md#reclamation-and-reporting).

The summary reports `removed`, `would_remove`, `kept`, `freed_bytes` and
`error`. Missing roots, protection refusals, elapsed inspection budgets and
lock contention are skips. The cleanup journal records deletions in apply mode.
