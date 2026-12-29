# Native Codex writer runs

The native head gate builds and stages one checkout-matched `pg-policy` executable for its changelog/docs and new-code checks. Both validators receive the admitted range. Head gate commands run at [build priority](operations/run-priority.md); the writer process and its turns run at agent priority.

Native Codex writer cards use `run_kind: "native-codex"`, `repo` (an explicit absolute local
repository path; missing or relative paths are refused before admission), and `base_ref` (a `refs/heads/...` or `refs/tags/...` ref that exists on `origin` or, for a lane head never pushed, in the host repository; a ref found in neither is refused by name before any worktree is made).
Submit through `python3 -m plangraph.spawner.cli spawn --card @card.json
--prompt-file brief.txt`. The usual admission/overflow policy selects the host;
remote forwarding rewrites `repo` to that host's configured repository. Public
repository allowlisting, fresh readiness and RAM caps still apply. Native runs
require at least 5 GiB free; the target checks again before starting and stops
Codex under 2 GiB. Targets need the updated Python spawner and `pg-spawnd` binary
on PATH (or built at `rust/target/release/pg-spawnd`), Cargo, Git and native Codex auth.
Before a run record is created, target-host admission resolves `cargo`, `git` and
`codex` on the caller's effective PATH. Missing or non-executable tools refuse
with `tool_missing: <tool>`. Configure the host's launch environment (the overflow
host's `env_file` for remote launches) to include the Cargo and nvm Node bin
paths where needed; admission does not source a login profile or guess paths.
For structured memory, an optional host environment passes
`OG_MEMORY_BASE_URL` and `OG_MEMORY_TOKEN_FILE` to the writer. A host without
these settings can run the writer without recall.
Records retain `tool_path` and `resolved_tools`. Relative PATH entries are made
absolute against the caller's directory so they retain their meaning in the
worktree. The writer, its resumed sessions and final gates all use that recorded
PATH, including tools launched by gate scripts.
The native worker snapshots repository Git configuration around each writer
turn. A change ends the run with `GATEFAIL git config` and records the previous
and current `core.hooksPath` values before head admission.

## Host preflight

Before every Codex turn, including a resume, the target checks the client version and the
unattended approval policy, then checks that a shell can run and Git can read
the worktree HEAD inside the writer sandbox. Each probe has a 30-second bound.
The native supervisor checks the selected client's Codex home for interactive
approval settings before it starts preflight.
Set a routing leg's `minimum_client_version` to require a newer Codex CLI.
Failed preflights retry after 60, 180 and 600 seconds and then report
`preflight_version`, `preflight_approval`, `preflight_shell` or `preflight_head`.
When one-minute load exceeds the CPU count, each reservation adds 45 seconds
up to a 90-second delay. The next launch discards an invalid or out-of-range
reservation. Stale base refusals show the refresh command
`git fetch && git merge origin/main`.

## Writer lifecycle

The writer supervisor samples available filesystem bytes on the host at the
worktree and any separately pinned Cargo mount. Before creating the worktree
it samples the nearest existing ancestor. A disk-floor refusal records the
limiting path and `available_bytes`. The start floor is 5 GiB and the live
turn stop floor is 2 GiB. A turn that has already exited proceeds to result
collection.

The supervisor saves `base_admitted` after creating the pinned worktree and
passing the second disk check. Managed hook installation, including any Cargo
target preparation it needs, follows admission. Native and batch writers
sample the 5 GiB start floor again after installation, before the first turn.
An installation or disk refusal ends the run with its reason. A successful
batch retry clears that reason before the turn. Fresh and resumed turns use the
same admitted item keys at the commit hook and trailer gate, including approved scope additions. Placed batches that acquire a claim during launch save the admission before the first turn and reserve the forge lane at its checked base. The [batch step runner](operations/batch-step-runner-actions.md) saves working-tree edits left by the writer through the managed commit hooks.
The native turn clears the previous turn's hook refusal before starting Codex
on Linux and Windows.
For these launches, publication checks the live Keeper claim at the Git push and pull request creation boundaries.
The batch watcher reads the lease binding from the saved admission after a spawner restart. It sends the acquiring run ID for grants that Keeper tied to that run.
Batch lifecycle tests cover disk refusals around worktree creation and the resume number
recorded after a failed finish.

The Rust worker defaults to main, fetches the base into a per-run ref, refuses
ancestry behind fetched origin/main, and creates a detached worktree in the
run state directory under `runs/<run-id>/worktree`, outside the repository. It runs gpt-6.2-sol
with the brief on stdin and defaults to high effort. Before the first turn, and again after a
relaunch onto a refreshed base, it runs `pg-ctx nav-build --commit <base> --default` in the
worktree so plain `pg-ctx nav <key>` uses that index. It saves `nav_index`
(`index_identity`, `index_commit`, `index`) in the
record before the turn starts. A failed build ends the run before any turn with
`context_refused: <error>`; a host without `pg-ctx` on the recorded PATH runs the
turn and records `nav_index.unavailable`. On older installations whose usage
output omits `--default`, the worker retries `pg-ctx nav-build --commit <base>`
and records `nav_index.warning`. Use the recorded commit and identity with
`pg-ctx nav --commit <base> --index <identity> <key>` on those installations.
Conflict-resolution cards set `merge.base` and `merge.other` to fully qualified
branch or tag refs. The worker pins both refs and starts an uncommitted merge
in a fresh checkout, including when the base is behind main. The writer receives
Git's unmerged index. Review requires a committed head containing both source-pinned operands.

A card may name `effort` `medium` or `high` directly. `xhigh` requires
`effort_decision: "D-<n>"`. Invalid settings refuse before Codex starts. The manifest
and ledger record the effort used. The feeder supplies the card's effort under
D-7758. [Feeder model and effort](writer-feeder.md#writer-model-and-effort)

The run record's `pipeline_progress` names the furthest verified stage and its
candidate `head`, from `admitted` and `writing` through `committed`,
`gates_passed`, `reviewed` and `pushed`. `gates_passed` refers to the pre-review
gates or, for `batch-steps`, the green fast-check stamp. The batch runner saves
its check, review and publication milestones when their steps succeed. A resumed
turn retains the milestones verified on its starting head. A changed head after
a relaunch starts at `admitted` or `committed`.

Review deferral can leave the process `completed` at `gates_passed`, and an
accepted run without a push target can end at `reviewed`. A quota stop can
preserve a head at the target in `pushed` while `pipeline_progress` retains its
verified stage. Terminal collection records the last observed head locally.

The worker leases a private Cargo target
for the run. Before every writer turn it ensures that directory exists on the
host, then uses it as both the Cargo target and build directory in the sandbox.
Owned fast checks reuse the target. Pool cleanup and disk hygiene protect the
target of an unfinished run even between leases. A lease that another
process holds (a reclaim of the run's target, the shared primary before the gate
policy build) is waited for, at most 30 minutes, which covers one real build. The
record shows it as `cargo_lease_wait` with `status` `waiting`, `holder` (`cache
lease held (holder pid N)`), `since` and later `ended`. Every wait ends before
`writer-control.lock` is taken, so `writer-stop` is accepted while a writer waits and
ends the wait at once. After the bound the run ends `BLOCKED` with exit 12 and
`cargo_lease_timeout`, which names the live holder; it is not retried as a
preparation error. The launch itself takes no lease. The worker releases the writer
lease before host push preflight and acquires a target lease for the Git push.
At terminal exit the worker can remove the target under its lease. A live Cargo
lock defers removal to the idle-target sweep. Removal also requires process evidence that no
process still references the target; without that evidence the target stays for the sweep. The [batch writer](../skills/batch-writer/SKILL.md) sets the workflow; the native worker drives its deployed steps in `rust/pg-spawnd/src/native_writer.rs`. The worker reads the writer's status file for each batch item. A turn that commits
and leaves items open continues in the same session with the remaining keys, with
up to six continuation turns. A turn with no commit beyond the base runs no gate.
After two no-commit resumes the run ends exit 7 `no_commit`.
The writer clears the commit hook receipt at each turn's start. When the last
commit was refused, a completed turn resumes in the same session with the
commit prompt and the hook's reason. Harness usage limits retain their own exit
status. The batch runner saves remaining edits through the staged gates.

Put commands intended for the orchestrator in fenced shell blocks in the status
file. Supply concrete arguments or a named configuration file. The native worker
refuses interactive `Read-Host` and `read` commands and angle-bracket placeholders
in those blocks. The run record names the line and problem before review starts.

Once the batch is written, the worker runs the repository's seconds-fast gates,
including formatting and Clippy for the changed crates, file size, code and docs
policy, item trailers and private scrub.
The launcher supplies the commit hook with the selected model and the same run
ID across fresh, resumed and lab turns. Before pushing an accepted revision, the
native worker checks the outgoing head with protected main policy while it holds
the mutation guard.
Pre-review Cargo lints use the writer's reserved target and the shared Rust
build settings for incremental compilation, debug information and parallel jobs.
Each Clippy invocation uses the 540-second Rust build limit so it can compile
dependencies on a cold target. A lint refusal names the step in the affected plan.
The lint plan uses the committed base-to-head paths so local writer reports
stay outside the crate selection.
The native language-gate wrapper runs the checkout's `pg-policy --fast-check`
for the pinned range, so bootstrapping the policy needs no installed CI CLI.
Fast-check replay tests run their fixture scripts through a fixture interpreter
that answers the pytest availability probe itself, so the Rust tests need no pytest.
Their fixture commits carry Writer trailers because the check runs the production commit gate.
Previous-failure replay skips packages removed from the current checkout and
continues with the remaining selectors.
The writer records the exact candidate head and review basis before launching a review.
The basis records the destination base, the upstream fork, the observed main and
the selected diff base. The review worker checks the upstream fork against its own
upstream ref and checks the destination SHA against the writer's Git pin. If main
advances during admission, the worker prepares the basis again.
Later review prompts list the writer's fix commits in first-parent order, excluding
commits brought in by integration merges.
The worker requests the Muse and SubQ seats through the spawner CLI (role
`review`, one `--writer-family` per family in the Writer trailers of base..head plus the
served writer model's family, read by `pg_worker_core::writer_families`, the reader
`plangraph review` shares). Admission can run the review on the writer's host
without a worker registry entry if the host has enough disk and RAM and its
placement policy allows worker runs. The diff card binds the exact commits.

An automatic review group checks assigned families against the full writer-family set.
When every seat lacks a parseable verdict, the group reports `NOREVIEW` and
the supervisor records `no_verdict`.
A group needs distinct reviewer families. Each seat counts by its witnessed
served family when available and by its assignment otherwise.
A completed seat with no served-family witness can count on its eligible assignment,
and the review result and round record carry `witness_kind: unwitnessed`. A seat
that supplies an unknown served family is refused. If either
the witnessed served family or the observed model belongs to a writer family, the
worker reports which evidence caused the refusal. When the served family differs
from the assignment and is outside the writer-family set, the verdict and round
history record both families in the seat's `family_note`.

The review worker owns the checkout and its Cargo target under one disposable run directory.
For a local Codex review, the process monitor reaps the child group before
the review owner removes that directory. Once the monitor confirms
cancellation, the caller waits for the owner to finish cleanup before
publishing its cancellation receipt. If cancellation races with normal exit
or timeout, the cancellation marker blocks another leg while the owner
finishes cleanup.
The writer keeps its inherited target for preflight. The worker releases the
directory at review teardown. `PLANGRAPH_NATIVE_REVIEW_CLI`, a JSON argv array, replaces
`python3 -m plangraph.spawner.cli`. The review prompt uses the versioned review
brief and includes the writer's done criteria and invariants, both SHAs, changed
public symbols and their first callers, the writer session log and any test evidence
already available for the exact head. The completed run's
receipt binds the worker host and head and carries the item key when one is
available. The local verdict drives the writer before CI evidence exists.
The review's `verdict.json` records the host, head and item key alongside the
skipped Keeper seat delivery. The last `VERDICT:` line must be
canonical. ACCEPT requires repository access and evidence in a `FILES READ:`
line. The review record sets `tested` from the reviewer's standalone `TESTS:`
report. A successful run exposes `review_test_status` as `reported` or `untested`
in its terminal record. An absent report or `TESTS: none:` is untested. A seat
that cannot run commands still votes: the driver runs the affected checks on the
accepted head before the push, the ACCEPT counts and `review.test_gap` keeps the
seat's reason. This holds only for a review the driver started itself: it writes a
`review-ticket-` file with the head into its run folder and names it on the card,
so a `native_writer_run` field alone waives nothing, and a seat whose record settles
on another computer needs its own `TESTS:` report. The `FILES READ:` line must name a
changed file of the seat's part (of the change, for an integration scope that lists
none). A statement that the seat had no repository, shell or tool access discards the
verdict, also in its `TESTS:` line.
When the host sandbox starts, the Sonnet seat runs scoped Bash commands in a
read-only checkout with writable build and test scratch space. If the sandbox
is unavailable, the seat receives the diff and uses Read, Grep and Glob. The
run records `sandbox_unavailable` and the review records why no tests ran.
A different `HEAD:` or weak ACCEPT is `no_verdict`, retried twice before the run
ends BLOCKED with exit 4. The review text is kept in `review_dir` as
`<head8>-<n>-<run-id>.txt`.
REQUEST_CHANGES resumes the same session with a pointer to a private brief
in the run directory. The file preserves the original brief byte for byte
before the follow-up instructions and review text. Later rounds review
the delta from the previous head when it is an ancestor. If that delta would
omit a previously accepted head recorded after final gates, the worker uses the
full destination-based range unless the destination already contains that head. After a rebase they
review the full diff and carry forward the previous findings. The HIGH+MED count of each review
goes to `round_counts`. Identified writers also record failed checks and review changes in
the shared batch ledger before starting a fix. The progress rule in
`round_progress.rs` uses that ledger and caps it at
`MAX_ROUNDS` (exit 3 with `round_stop` `round_cap`, `high_file_churn`, `no_progress` or
`slow_progress`; `no_session` when Codex
reported no session ID to resume). ACCEPT starts the affected tests and lints.
The exact-head receipt at `<git-dir>/fast-checks/<head>` keeps check timings and
results. Read it with `plangraph fast-checks --stamp-green <head>`. The worker
records passing fast checks only after validating the receipt for that head.
A missing or invalid receipt makes the fast-check result fail. A gate process that exceeds its deadline runs once more on the same head and reports a gate timeout if it expires again. Native receipts
also enumerate named live checks that the worker skipped.

Native affected checks use the fleet dispatcher to choose the least-loaded
eligible host. Before that host returns a red pytest check, it retries failed
nodes in files outside the writer diff once with parallel workers disabled.
The retry uses the checkout's pinned Rust toolchain and requires a reported pass
for the named node. It clears the initial failure when every red node recovered
and the original run completed collection and execution.
The run record also keeps the previous attempt's named pytest and Cargo failures
for the next check host. That host runs those exact tests first on the new head.
If any still fail, the worker reports those failures before running the affected
suite. A passing replay proceeds through the regular receipt checks.

A red check sends the whole output to the same session, up to two fix turns. The
accepted review covers a check fix that changes at most 50 lines since the reviewed head
and touches no gate path. A larger fix or a gate-path change calls for a delta
review. An accepted review can only extend to a descendant commit, and each fix
needs a passing stamp on its own head. The worker pushes with
both acceptance and that stamp to the optional `push_ref` (`refs/heads/...`).
A refused push records its head and gate output in `push_failures` and gives the
same session up to two fix turns within the overall review cap. An unchanged
head ends the run with the original gate output. A successful push records
`status_line: DONE`.
Group independence checks the family of each observed model.
The review seat follows the current spawner route. A card can pin a seat with
`review_leg` and an audited `review_override_reason` of at least ten characters.
The review record includes the selected leg and its harness. Before each
automatic review attempt, the worker checks the host's route for repository-capable seats.
A deferred review records `review_status: deferred_to_batch_seat`.
`review_causes` copies skipped legs, reasons and evidence from the review route.
Quota resets appear as `evidence.reset_at`. Before batch review, the worker runs
fast checks, verifies the head and records acceptance in `writer_checks_only`.
If missing test evidence alone prevents a verdict, single, paired and split
reviews end after one attempt as `review_setup_gap` and record the head locally.
Each split scope needs two independently served seats accounted for before a test gap can end the review. A resumed writer can issue a fresh ticket after a late review returns a test gap.
The card's `review_dir` selects a target-host directory; the default is
`<worktree>/reviews`. The run record stores `writer_status_path` and
`writer_slices_path`. A card can set either path explicitly using an absolute
target-host path directly inside the review directory. Without explicit paths,
the files are `status.txt` and `slices.json`. With a separate status path and no
slice path, the slice file uses the status path with a `.slices.json` extension.
Review prompts quote both files as writer evidence and mark absent artifacts as
missing.

A feeder-owned writer can [report a structured block](feeder-decision-evidence.md#parked-work)
from a clean admitted head. The supervisor records `blocked_no_diff` and ends
the turn without retrying it. A reopened writer starts with a fresh outcome.

When a writer turn reports DONE for its exact HEAD, the native host calls
`plangraph slices define` with the status artifact, head and keys previously
created by this run. The command validates the file before opening the keeper.
It creates missing lanes, revises definitions owned by the run and reports
conflicting foreign keys as skipped. Criteria revisions carry the reason and
artifact evidence that the Keeper requires. Revisions preserve stored priority.
A refused edit is reported by key and the command still submits new lanes.
If a create reply is lost, the command reads back the definitions it attempted
to create. Matching read-backs are recorded as `reconciled` and remain owned by
the writer for later revisions.

The driver saves the writer's session ID and head before it registers slices, so
a cancelled run can resume in the same session. A malformed file gets one
correction turn in that session. The run keeps each registration
result in `writer_slices` and continues to review and check the head when
registration is refused. Operators can retry a corrected artifact with
`plangraph slices define FILE`.

Live acceptance requires seven days across all writer hosts with no slice artifact
older than its writer's DONE line without matching Keeper keys.

When a native batch brief provides no status-file path, put one
`SKIPPED <key> <reason>` line per skipped item in a commit body above its trailer
paragraph. The review prompt includes these lines for items in the brief and
the exact committed range. A later non-merge commit's `Plan-Item` clears the skip.

By default the writer child runs Codex with `sandbox_mode="workspace-write"`
(`native_writer_sandbox.rs`; AGENT-JAIL step 1, rule 6.7). Network access stays on because the
writer fetches and builds. Beyond the worktree the writable roots are named: the leased Cargo
target, the review directory, the run directory and the repository's and worktree's git
directories. The supervisor creates the admitted primary Cargo directory and prepares
the run's private target before the sandbox starts. If primary directory preparation
fails, the launch refusal includes the path and the filesystem error.
Fresh launches and resumes set the worktree explicitly with `--cd`
and pass its own Git directory with the exec-level `--add-dir` flag so the index
and HEAD can be updated during a commit. The child's environment is an allowlist (`ENV_ALLOW`: home, locale, harness auth,
git identity, ssh agent, proxy and TLS settings, cargo and rustup homes); every other variable of
the supervisor, including host secrets, is dropped. A canary run on a worker host comes first
after a change to either list.
Package placement requires a fresh `workspace-write` record from `pg-host-readiness`.
The probe starts Codex's sandbox and commits in a scratch linked worktree using the
same sandbox overrides as the writer. On Linux, the writer account's AppArmor policy
must allow Codex's Bubblewrap helper to create its user namespace. A denied sandbox
startup marks the host unready.

### Opt-in credential read denial

Set `PLANGRAPH_NATIVE_WRITER_READ_DENIAL=1` for new supervisor runs and
readiness. With the setting absent or `0`, new runs and readiness use the
existing workspace-write path. At the first turn, the supervisor binds the
enabled inventory to the run. Saved runs reuse it even from a CLI without the
flag. A matching policy file from an interrupted first publication can be
bound before the first turn. A missing or inconsistent saved binding refuses
an enabled run. Legacy saved runs keep their existing workspace-write behavior.
The enabled profile keeps the worktree, Git directories and admitted scratch
roots writable. Before each fresh write or resumed fix, preflight checks the
resolved profile and requires a synthetic private file to be unreadable inside
the sandbox, a separate control to stay readable, and the original private
marker to remain readable outside. Missing rules, a readable private marker
inside, or a changed marker refuse the turn. Transient failures keep the
existing retry budget and may be retried with an explicit resume of a saved
session. Labs probe through their resolved launch wrapper.

The built-in inventory covers Codex `auth.json` under the default and effective
Codex homes, including a symlinked or dedicated lab home. It covers Keeper
`keeper.json` and `reader.json` under the default, XDG and local-share Plangraph
directories, configured Keeper profile paths, and the files selected by
`PG_CONFIG` and `PG_TOKEN_FILE`. Public site settings can add paths under
`[sandbox]`. An explicitly selected `PLANGRAPH_SITE_CONFIG` must be readable.
Path resolution covers both link names and their targets. The supervisor
revalidates the bound paths and active inventory just before model launch.
Unresolved links or new aliases outside the bound inventory refuse the turn.

SSH keys, agent sockets, host-key records, HTTPS credential stores, other
provider credentials and memory credentials are outside the built-in inventory.
Denying the entire SSH directory would hide user host-key and revocation
records. Denying an HTTPS store used by a credential helper would break its
authenticated fetches. Those transport cases need separate coverage before
their credential paths can be denied. An installation using a covered Keeper
path for Git or memory authentication must retain the default profile until
those paths are separated.

For live readiness on an approved host, precreate a disposable directory
named `plangraph-denial-probe` and put only the fixed synthetic marker inside:

```sh
probe_root=$(mktemp -d)
probe_dir="$probe_root/plangraph-denial-probe"
mkdir "$probe_dir"
printf '%s\n' 'plangraph disposable read-denial marker' > "$probe_dir/marker"
```

Have the supervisor configure the absolute `probe_dir` path in
`[sandbox].additional_read_bans` in the public site policy used for the check.
Run the installed probe against the intended checkout with scratch outside
that boundary:

```sh
PLANGRAPH_NATIVE_WRITER_READ_DENIAL=1 pg-host-readiness --credential-probe --project PATH --codex CODEX --scratch-root "$probe_root"
```

The selected directory's existing deny rule must block its marker. The control
is outside that directory. The command refuses without the precreated marker
and refuses `--json` with this selector. `CONFIG-MARKER-DENIED CONTROL-READABLE
MARKER-UNCHANGED` reports the observations for that configured boundary.
Regular opted-in workspace-write readiness uses the same configured marker and
also tests Git commits in disposable checkouts. Relative `CODEX_HOME` follows
the intended project in readiness and the worktree in a writer launch. Synthetic fixtures cover
arguments and refusals. Real sandbox proof, the same-session SSH canary and
three-host evidence require approved-host runs.

Run the live write-boundary and Git fixtures on a candidate host:

```sh
cargo test -p pg-spawnd --manifest-path rust/Cargo.toml --bin pg-spawnd native_writer_sandbox::tests -- --ignored
```

Run records retain host, pushed base ref and resolved SHA, worktree, session ID,
final head, resume count, fast-check result, every review round, the last review
path/text/verdict/run ID, pushed ref and exit code. Exits are 0 accepted, 3 review
changes at the round stop, 4 no verdict, 5 base or card refusal (stale or unpushed base, `effort_invalid`,
`effort_needs_decision`, a `push_ref` outside `refs/heads/`), 6 writer failure,
7 final gate failure, 8 start disk refusal. Worktrees and logs remain for recovery.
Exit 9 reports `result: BLOCKED` when writer relaunches are exhausted or their
disk/base preparation fails. Exit 11 reports `result: QUOTA` when a turn hits the Codex
usage limit: the run books the limit for every routed Codex leg and sets
`status_line` to `QUOTA <reset>` (`quota_limited` holds the message and reset time).
A resume clears these fields. An interrupted review fix keeps its commits in the
worktree for recovery. Other quota stops publish the committed head through the push gate.

Run `pg-spawnd resume RUN_ID --prompt-file PATH` on the writer's host for an
external fix round. Use `--state PATH` when the run has a custom state root.
A resume that starts a writer turn [claims its keys](native-writer-progress-admission.md#claim-before-start)
again and refuses a key another writer claimed.
The run must have ended, and its worktree must still match any saved final head.
A review fix also requires the current head to match the reviewed head and the
tracked files to be clean. The run records the review round, input head and
session in `writer_fix_round`. Its output head becomes eligible for review and
publication when that turn completes with a clean worktree.
When a native review accepts the exact checked head, its `head_acceptance.writer`
records the session ID and worktree alongside the head and seat evidence. Earlier
acceptances retain their writer identity when a later fix changes the current head.
A cancelled run with a saved session and no final head resumes from the current
HEAD of its recorded worktree. A run with surviving processes cannot resume.
The cancel response includes `resume_cmd` when the native run has a saved
session. Replace `PROMPT_FILE` with the file of instructions for that session.

Use `plangraph-spawn recheck RUN_ID` to review, check and publish the saved
head again without a Codex turn. The owning worker requires the recorded
worktree and exact HEAD before it acknowledges the new round.
The command reuses the recorded Codex session, tool PATH, worktree and review
directory. It runs the same gates and exact-head review before publishing the
new result. The record keeps the previous outcome in `resume_from` and the
ledger appends a row for the fix round's usage.

Before a native push, the owning host checks its admitted shared Cargo target
against the cap. If needed it reclaims identified Cargo output under the target's
exclusive lease. A Git directory, active build or held lease can leave the
target over cap. The run reports the refusal with `push_pending` set to the
accepted head. On resume the worker verifies the same HEAD, ACCEPT and green
stamp, reruns final gates and retries publication without another writer turn
or review.

For a numbered fleet writer, `fleet-launch --respawn --session writer-NNNN`
uses the saved session on the selected host. See the [fleet launcher contract](SPAWNER.md).

Queue a scope change with `plangraph_agent_steer` using `run_id` and
`message`, or pipe the message into
`python3 -m plangraph.spawner.cli steer RUN_ID`. Both routes can take an
explicit configured host when the parent lacks a local receipt. The worker
prepends queued messages to its next Codex resume and records their delivery
times in `steer_messages`. The receipt reports queue acceptance immediately.

A typed steer or resume can include `add_items` and a routing `decision`.
Keeper must show each additional key as claimed by the principal recorded at
launch. The worker adds verified keys to the run and its `Plan-Item` trailer
allowlist. Use `--add-item KEY --decision D-ID` on the CLI. The worker checks the
digest of `native-request.json` at reopen and at the trailer gate.
If an admission resolves the trailer refusal for an existing commit, the
worker can resume the same session once to record the new key's disposition
with HEAD still at that commit.

Native records include each Codex turn's start and end in `writer_turns` and
the review's `accepted_at` timestamp for the throughput collector.

The live Rust supervisor persists a `manifest` in the run record before launching
Codex: name (run ID), host, worktree, original brief, effort and `try_count`.
A killed/crashed CLI, failed CLI execution (including exit 127), or exit without a
`turn.completed` result event starts a new Codex session with the same brief.
Before relaunch it checks the existing disk floor, fetches and merges origin/main
into the same worktree, preserving writer commits. If the refresh creates a merge
commit for an assigned writer, its message ends with an admitted `Plan-Item`.
Dirty-tree or merge failures
stop with BLOCKED; no reset or cleanup discards work. There are at most three
writer attempts (two relaunches), separate from missing-review session resumes.
A relaunched session receives the open findings of the last REQUEST_CHANGES review;
round counts carry over, so the cap holds across relaunches. An interrupted
review fix keeps its publication guard until the replacement session completes
a turn and leaves a clean worktree.
The last writer failure remains in the record for the orchestrator.

This first relaunch slice covers failure of the writer child while the native
supervisor survives. Recovery after supervisor death or a host restart, including
startup manifest discovery and process-identity fencing, remains open. Persisted
manifests retain the inputs needed for that recovery; they are not yet replayed
by a replacement supervisor.
This slice uses the existing POSIX SSH overflow transport; Windows readiness,
worktree paths, disk probing and native process supervision need a later port.
The plan-order launcher scripts remain until the migration slice.

Overflow receipts keep target process identity under `remote_process`; origin
watchdogs never sample that PID locally. Cancel is forwarded to the target by run
ID. A failed SSH cancel leaves the last known run status intact with a query error.
Set `parent_session` on the card to receive terminal results in that session's
inbox on the supervising host. A refused launch also raises a Keeper finding
when the run is linked to an item. Native admission rechecks transient disk and
cache limits during its admission window (120 seconds by default). A refusal
after that window ends the attempt. The caller must submit a new launch.

The Rust MCP bridge delegates native launch, result refresh and cancellation to
the same Python owner. Remote receipts refresh before returning a result; cancel
reaches the Python supervisor locally or the target host over SSH.

## WSL executable selection

The native writer resolves `codex` from PATH before starting the Codex process.
It refuses a selected executable under `/mnt/`, including a Linux-side symlink
into that tree, with `tool_wrong_platform`. A Windows npm shim can otherwise
pass a presence check and then fail looking for `@openai/codex-linux-x64`.
Missing executables report `tool_missing`; the launcher does not fall through
from a rejected Windows executable to another PATH entry.

For a WSL writer started through `ssh ws-build wsl -d Ubuntu -- bash script`,
the invoked script must export the Linux install directory before launching:

```bash
export PATH="$HOME/.local/bin:$PATH"
# Then invoke the writer launcher (or pg-spawnd native-writer request.json).
```

Non-login `bash` does not load the login-shell PATH setup. Install Linux Codex
in `$HOME/.local/bin`; the export also lets npm's Linux shim find Linux tools.
The external `codex-writer.sh` is not tracked in this repository; the guard here
covers the native writer path.

## Health check

After a spawner move, each target must answer `pg-spawnd health --json` with exit 0;
`pg-spawnd` has no `--version` verb (advertised verbs include `probe`, `serve`, `shim`, `health`, `agents-view`, `ledger-report`, and `resume`).
Route listings never show `native-codex`: it is a card `run_kind` that spawn sends past routing
(`src/plangraph/spawner/cli.py`); native dry runs are refused (`src/plangraph/spawner/overflow.py`).
Check routing with a review dry run from a fresh `python3 -m plangraph.spawner.cli` process.
Make the first native-codex run after a move a small canary; check its run record for the exit code and review path before real writers use the spawner.

## Writer statistics ledger

Each terminal native writer attempt writes an immutable row in
`runs/<run-id>/ledger.jsonl`. The first row describes the initial run.
Explicit fix rounds append rows tagged with their `resume_number`.
The batch fix receipt also requires a class-search row per review blocker.
The format and churn rules are in [Native writer progress admission](native-writer-progress-admission.md).
Repeated saves of the same row are idempotent; differing rows are refused. Atomic
private writes and the existing nonblocking lock prevent partial or duplicate rows.
A failure is printed and retained as `ledger_error` in `record.json`.
`pg-spawnd ledger-report <state-directory>/runs` prints JSONL totals by UTC end day.
Each metric also has an `<metric>_unknown` count; unknown data never means zero.
Malformed rows refuse the report. Interrupted runs without an end record have no row.

Rows include the host, requested model/effort, exit code, elapsed wall minutes,
committed additions plus deletions through the final head (binary files contribute
no text lines), and tokens. An initial row measures from the admitted package base.
When a clean review-base record matches the final head and Git proves that its
recorded main descends from the package base and is contained in the final head,
the line count starts at that main commit to exclude upstream work. A resumed row
starts at the previous writer head when recorded. Text `tokens used` summaries accept
comma separators; native `turn.completed` usage sums input plus output across
resumes. Cached input is already included in input. If both representations are
present they must agree, and are counted once. Missing usage is null.

This slice counts the single `item_key` supplied to the native wrapper as given;
it counts done only after success with that key in a new non-merge commit's `Plan-Item`.
Missing item identity is unknown. `review_rounds` counts canonical reviews observed
by the wrapper, excluding probes with no review; HIGH/MED held are zero on ACCEPT
and unknown otherwise. These are wrapper measurements, not inferred counts of the
writer's internal self-review rounds. Native launch failures before the Rust wrapper
starts have no ledger row. Batch landing statistics and legacy wrappers remain open: this slice does not
close plangraph:LEDGER-AUTO-FILL, whose land-row part needs its own keeper item.

Reviewer findings and queued steering messages enter writer prompts in
delimited blocks. They use the same delimiter escaping as inline review
diffs, including when a writer restarts with open findings.

## Test selection

Fast checks on a `batch/*` branch validate open part heads against the same
record as the [pre-push open PR check](rust-hooks.md#pre-push-open-pr-check)
before running tests for the batch diff.

`pg-spawnd head-gate --worktree DIR --base REV --head SHA --brief FILE`
runs the same completed-head checks used by native writers. It emits a JSON
diagnostic and can persist it with `--record FILE`. An optional `--words FILE`
selects the private scrub vocabulary.
Native writer turns use the same default vocabulary location as publication
and the agent inventory, under `$XDG_CONFIG_HOME/plangraph` or
`$HOME/.config/plangraph`.
The gate refuses a script removed from the base or missing from a sparse checkout
when that script is tracked in the checked revision.
When the checkout supplies the policy crate, the head gate builds and stages
its Cargo-reported executable under the gate's Cargo lease before running the
language and Class-Search checks.
When the head tracks the [writer gates](ci-gate.md#writer-gates) entry, the head
gate runs `plangraph ci writer-gates` for `origin` on it in place of its own
format check and the pre-review lint calls, and dropping the entry is refused. The review push refuses a worktree without
[writer hooks](operations/spawner-writer-launch.md#writer-clone-hooks).
Publication tests use a scratch target and disk-pressure state so a hold on
the host does not affect the fixture build.
The writer keeps a private target on the work drive across turns and resumes. The run record keeps `first_check_ended` once a check of the writer has passed or failed; from then on the writer no longer counts as one whose build still needs room on its drive, also when a later check runs again.
Its Cargo commands use incremental compilation according to the host's Rust
build settings. The pinned sccache 0.21.0 runs incremental compilations locally
and can serve non-incremental compilations from the host cache. The policy
build probes the compiler afresh with the same wrapper settings.

Fast checks run affected Python files and named Rust integration targets or unit
modules. Prior-CI replay uses the same Cargo test target parser for failure hints.
Shared configuration can request broader coverage. The selector records
that deferral and keeps the affected plan. Use `plangraph fast-checks --train` on a
checked-out `batch/*`, `train/*` or `land/train-*` branch for full selection.
A changed Rust support file under a package's `tests` directory selects unit
tests only when a source module includes that file through `include!` or
`#[path]`. Replayed pytest nodes run with `-rfEp`, so the log names each passed,
failed and errored node; a test step that succeeds without that evidence fails.
A saved check marked `running` is retried if the writer resumes on that head.
Hosted checks consume the same affected Rust plan and run the full archives only
for a merge candidate or a trusted full dispatch. The planner batches test-reference
lookups so train-sized path lists fit within the Windows process command-line limit.
Changes to the review launch path select the `pg-spawnd` prompt transport
integration test even when the test-reference lookup finds nothing. It starts
the real launch adapter with the checkout-built policy CLI. Launch and readiness
honor an explicit `PYTHONPATH`, with the trusted checkout as an import fallback. See
[CI gate](ci-gate.md) for the direct local invocation.

Fast checks replay each pytest node cited by a `Fails-at-Base` trailer in
`origin/main..HEAD` once at the integration base. Invalid pins, malformed
trailers, and failures that do not reproduce fail verification and identify
the claiming commit and test. Fast checks still report their selected head
tests, and a green result requires both the verification and the head checks
to pass.

The native writer unit tests include a simulated driver in the test module to preserve test names.
It can simulate Python freeze refusals for a set number of turns to verify that the same session
receives the Rust port brief and that repeated refusals end the run after two retries.
The lifecycle integration fixture supplies its cards from Rust and gives a reason
for testing bases on the fixture's pushed and host-local refs. Its sequential writer cases use
one place from a private host registry, so admission follows the fixture's capacity on smaller CI runners.
The shared Rust Codex fixture names the assigned item in commits from admitted runs and typed briefs.
Its waits for a fixture file or process last up to 60 s. A wait also fails at once, with the run record,
when the run it watches is no longer `running`.
Batch completion requires a disposition for each admitted item key. Headings in
item descriptions do not add assignments to an admitted batch. The supervisor
checks the same status path it publishes in the writer record. When items
remain open and the writer reports a `BLOCKED` reason, the supervisor records
that reason with the outstanding keys and ends the attempt before review or
checks.

After lint and build pass, fast checks run each selected test step. For Rust unit
tests in support files, selection follows the source module's actual include path.
A red receipt lists the failed steps, and the closing test block names the
reported Cargo targets and pytest node IDs. If pytest discovery fails, the run
records a failed Python step alongside the Rust results. A wall time beyond the
300-second budget adds an alert and an overrun row to the receipt. The verdict
comes from the check results, and each check retains its wall time.
The test vacuity command uses the same libtest result reader for Cargo runs.
It requires an observed test result before accepting an exit status as evidence
that a test passed at the head or failed at the comparison commit.

If the deferred-slice handoff is refused, the writer record keeps the error
under `writer_slices` with the commit it refers to. The committed head proceeds
to checks and review.

Native checks replay a named failure once when the test file is outside the
diff from the writer's admitted base. A passing replay records a flake in the
head's check log. Changed tests and failures without a usable test name keep
their original outcomes.

## Fast-check placement

A native writer selects the least-loaded eligible fleet host once per committed
head. The run record saves the choice and reason in `fast_check_placements`.
Selection checks available memory, CPU load and disk space. The writer's host
is the fallback when no host qualifies. The selected host starts the check
with an idle warm Cargo slot or an isolated temporary target. Remote checks run through `plangraph host-run`
and the writer imports the validated green receipt for the exact head before
review or push.

An affected-test timeout on a loaded check host leaves a red receipt there.
The native writer retries the same head on its own host after a remote timeout
of this kind. Local loaded-host timeouts use the build-capacity backoff.

When build capacity forces a retry, the writer records the affected build host
and the start of the backoff, releasing its writer place while it waits. Its
item keys remain held. The supervisor clears the wait before retrying and
clears stale wait markers when a new supervisor takes over. It records the
review wait separately while a review is in flight.

## Resume a fix round

`plangraph-spawn resume RUN_ID --prompt-file PATH` routes a fix round to the native
Codex writer's owning host. It can resume an ended cancellation when the saved
session and worktree are still available. The worker verifies any saved final
head against the worktree. If cancellation interrupted the final head write,
it resumes from the recorded worktree's current HEAD. Surviving processes
prevent a resume. Before starting the next turn, the worker saves the run as
`running` with the resume supervisor's PID and Linux start tick. See the
[native writer run contract](native-codex-writer.md).

Follow the [branch and landing rules](../AGENTS.md#branches-and-landing) for
native writer work: start from green main and return the committed head for its
pull request. Report any launcher base or publication behavior that conflicts
with those rules. A card that pins a work base supplies `base_reason`.
Batch completion reads item dispositions from the same status path published
in the run record. For an admitted run it uses the lane's recorded membership,
so headings in the brief body cannot add work to the batch.

The lane publication helper validates a green stamp for the exact head and
prepares the destination ref and designated receipt ref for an atomic push.
The caller supplies the remote endpoint and owns the publication attempt.
