# Detection checks, every beat

Run these after the beat lines of `SKILL.md`. Each check names what to read, the signal and
the action. A signal is a finding: act on it the same beat (fix, re-dispatch, or file an
incident on its class item), never wait for the next round to see whether it clears.

An urgent oversight finding also arrives on the bus, as `URGENT <id> <check>` and its
summary; several of one run arrive as one `URGENT <n> lines waiting` message that names
the command listing them. A line stays due until the bus confirms it, so each run sends it again and it can
arrive twice; a summary that starts with `recovered:` was still due when its condition ended.

## Contents
1. Run endings by layer
2. A writer told to commit again
3. Flaky tests on unrelated heads
4. Build capacity
   - 4a. Placement and drives
5. Review seats
6. Claims that lapse
7. Quota runway
8. Duplicate work
9. Stale waits
   - 9a. Hand steps and hosts
   - 9b. Standstill recovery
   - 9c. Queued starts during a pause
10. Changes on the same path

Throughput item counts match repository names without regard to case.

## 1. Run endings by layer

Read every run that ended since the last beat: `status`, `reason` and `completion` in its
`record.json`, and the writer's last message (`native.last`) in the run directory. Sort each
ending into a layer before you act:

| Reason seen | Usual real cause | Layer |
|---|---|---|
| `no_commit` with "head is final", "slot busy", "lease held" in the last message | gate could not run | infra-capacity |
| `fast checks failed` whose only error is a slot or lease wait | gate could not run | infra-capacity |
| `weak_verdict` with "two distinct review families unavailable" | no review seat | infra-seat |
| `harness_limit`, `limited_until`, HTTP 429 | provider quota | infra-quota |
| `base_stale: behind=N` | main moved | infra-host (rebase) |
| `stalled_no_leg`, `run_terminated_before_leg` | dispatch or lease wait | infra-capacity |
| sandbox, PowerShell, read-only file system, socket errors | host or sandbox | infra-host |
| a test or review finding in the change | the change | change-check / change-review |
| "needs authorization for <path>" | write set too small | writer-scope |

Act on infra layers at the infra: free or add the slot, seat a reviewer of an allowed family,
rebase, grant the scope. Resume the writer only for change and scope layers. Count endings per
layer per day; an infra share above a third of endings is the first item of the next batch.

## 2. A writer told to commit again

Two endings of one run with the same head and no new commit mean the driver asked for a
commit the writer could not make. Read why from its last message and fix that cause; a
follow-up that only repeats the request burns a writer turn and its whole context.

## 3. Flaky tests on unrelated heads

A fast-check or CI failure in a crate or test file the head does not touch is a flaky test
until proven otherwise. Record it as an incident on that test's class item (or the flaky-test
class item), rerun the check, and never send it to the writer as a finding. A test that fails
three different heads in seven days goes on the quarantine list of its item.

## 4. Build capacity

Per work host: pool slots and their lease holders, free space on the filesystem that holds the
cargo target, the size of the primary target between beats (a drop during builds means the
cache was trimmed in use), fast-check wall time against its budget. Slots below what disk and
memory allow, a slot held by a process that has ended, or wall time over budget on two heads
in a row is a finding with the measured numbers.

## 4a. Placement and drives

Count runs per host and role alongside effective CPU, available memory and free space on every
work drive. Flag concentration by role when another host admits that work, including all writers
or all build-capable review seats on one host. Flag an unused drive only when eligible demand for
its configured purpose goes unserved under the drive policy. A fallback stays idle when the
preferred drive can serve all demand. Flag a chooser that ranks by memory alone. Keep these checks
after placement items are done.

Before dispatch, verify the spawner's resolved host and paths against the configured drives for
the worktree, Cargo target, caches and run state. Resolve symlinks and identify the mounted
filesystems, since a path can point back to root or home despite its name. Every movable work
path must resolve to a drive allowed for its purpose. Include fixed state and every other
required volume in the floor check. Read free space on each required volume and its backing
drive. For a virtual disk, use the smaller free-space reading from inside it and from the drive
that holds its file. Require CPU and memory headroom and the free-space floor on every required
filesystem. Block a start on any mismatch or missing evidence and have the dispatch owner correct
it. When the run starts, check the actual host and paths in the saved run record against
the verified placement. Have the dispatch owner address any discrepancy. A queued receipt alone
does not verify placement.

Verify what filled root or home. When work lies in the wrong place there, flag the affected runs,
build folders or caches. With room on an eligible work drive, report a placement finding and have
the owning role move the work, handle cleanup and repair the drive setting. Report verified failures
of non-movable state, such as Keeper or merge-close cursor writes, even with spare space elsewhere.
Give the affected filesystem, measured cause, failed operation, risk and required intervention.
Escalate when recovery needs the operator.

## 5. Review seats

For each writer family in flight, ask the route which review legs it would seat for that
family (role review, the writer's family excluded) and read each leg's state. An empty list
means every head of that family will end without a verdict: seat the allowed fallback seat
explicitly with `--leg` and report the gap the same beat.

## 6. Claims that lapse

Compare each orchestrator's claimed items with its live runs and lease ends. A lease ending
before the next beat with a live run behind it, or a renewal unit that has not run within its
interval, is a finding: renew now and name the stopped unit.

## 7. Quota runway

Read the remaining share of each model pool and its change since the last beat; divide by the
burn per hour for the hours left. Runway shorter than the time to the reset decides the next
spawn: spend what is left on work closest to landing, never on optional rounds.

## 8. Duplicate work

Before you brief a spec writer or a writer, search main and every open lane for the item's
spec and commits (`git log --all --oneline -- docs/specs/<ID>.md`, `git log --all --grep <ID>`).
Work that exists is merged or fixed, not redone.

## 9. Stale waits

A run, unit, pull request, merge queue entry or GO request with no state change for two beats is a
finding. Find what it waits on and unblock it or report who must.

A question to the operator never stops a project. Put it with a default, go on with the default
where it can be undone, and otherwise with the ready items the question does not touch. When a missing
answer or a used-up model would leave a project without a writer, that is a standstill: say so to the
operator at once, with the one question that ends it, and prepare the next batches meanwhile.

An order to start work is no proof that it started. Look for the writer and its first commit or file
change within 30 minutes; without one, find the cause.

A repair that would have found a standstill by itself goes before all other new work.

Sessions wait more quietly than runs do. In every beat:

1. List the projects with open items in the Keeper and the session that coordinates each one. Check
   every active pause, hold and saving order first: a session it stopped stays stopped until it ends.
   The hold check applies to every start, wake and restart, also a recovery from the handoff.
   A project with open work, no active hold and no running session, or with one idle since a hold that is
   over, is a finding: send attended-impl (not yourself) the request to start, restart or wake it in
   this beat. The end of a saving order or of a pause wakes every session it stopped, not only those of
   the largest project.
2. Read the unresolved questions of every session across all its state updates, its section for the
   overseer, its inbox messages and its predecessors' files; keep every unresolved question across
   handoffs, whatever its time, and use the last acknowledged point only to find new entries; the
   latest update alone can hide an earlier open question. Every line that asks, blocks or names a
   default "after your answer" gets its answer now. A line older than one beat was missed, so say so in
   the checkpoint and answer it first. Record the new acknowledged point.
3. Read the open questions and tasks of the operator in the Keeper. An answer that was given in a chat
   goes to attended-feed first; once it has written the decision row and its id, write it there with that id. A question
   whose reason is gone is closed.
4. For a session without a new commit, run or state line for 60 minutes, read the end of its transcript.
   Waiting for a run that has ended, for a dead session or for an approval is repaired by you or, for a
   start or restart, by attended-impl on your request; a hung session is stopped and started again
   from its handoff by attended-impl, after the hold check of step 1.

Write the count into the checkpoint line: sessions running, sessions waiting, lines answered.

## 9a. Hand steps and hosts

Evidence: operator tasks closed since the last beat, shell commands in the operator's messages and in session handoffs or command records, `plangraph setup check` and every explicit component check per host.
Finding: a host step, also on its first run, with neither a setup component nor a recorded one-time reason, a check that reads fewer components than the host-setup guide names, a program that
the guide requires and a running host lacks. Action: item, and the step joins the installer; the hand script is deleted after it.

## 9b. Standstill recovery

Verify delivery of the start request to the current coordinator and check its liveness. File the
missing supply as an item in the same turn. Route recovery to attended-impl if delivery, liveness
or ownership is uncertain or a live coordinator still owns the work. Check the handoff, request,
run and claim records for competing work.

Have attended-impl retire the original request and its pending launch authority and settle any
queued start. Read back the retired request and launch authority in the existing records and verify
the sole owner and batch scope in the project handoff. Require proof of retirement beyond a queue
snapshot or handoff note. Before taking over, confirm that the original coordinator cannot act on
the request after recovery and that no active run or launch is pending. If any proof is missing, or
any hold applies, leave recovery with attended-impl. Recheck authority, pauses and competing work
just before the one spawner start, using the placement checks in section 4a. Keep ownership until
a live coordinator acknowledges the batch and accepts dispatch in the handoff.

## 9c. Queued starts during a pause

Have the dispatch owner hold or cancel affected queued starts and suspend their retries. Preserve
the batch and its work for resumption. Read back each affected run's held or cancelled state from
the queue and run records. Record that evidence with the pause, its scope and recovery condition
in the handoff. If a hold is unverified or a queued run has already started, report the gap and
have the dispatch owner apply the pause to that work. Keep the hold in force until the operator
lifts it, including when capacity returns or quota resets.

## 10. Changes on the same path

When two or more changes to one path (build, leases, disk hygiene, host moves, routes) went
live since the last beat and failures rose, treat the changes as the first suspect and roll
the newest back or isolate it on one host before anything else.

## Landing and writer health

The installed `plangraph oversight run --due` checks these conditions every
five minutes. Urgent findings go to `attended-impl` and `routing`. The check
limits live in the oversight schedule and can be set in
`PLANGRAPH_OVERSIGHT_CHECKS`.

| Check | Default condition |
|---|---|
| `landing.train-age` | Ready PRs are in alpha and no head built by `land-train` has landed in six hours. |
| `landing.train-provenance` | An open or recently merged train PR lacks a build receipt for its exact head. |
| `writer.early-end` | Three or more native writers with the same stop reason end before their second turn in an hour. |
| `writer.review-hold` | A review or waiting writer exceeds its recorded deadline, or one hour from the start of its wait when it has no recorded deadline. |
| `landing.ci-per-item` | Main push test workflow runs exceed distinct merged items over the latest complete 24 hours of landing telemetry. |
| `keeper.close-age` | Priority-10 work is open and nothing has closed for two hours. The checkpoint also records the past hour's close count. |

Train age uses forge ancestry for ready heads missing locally. Unresolved
ancestry marks the sample incomplete while confirmed ready heads still count.

The forge checks read the checkout set by `PG_REPO`, which defaults to the
stable Plangraph checkout under the user's home. Set `PLANGRAPH_THROUGHPUT_REPO`
in the oversight environment when that checkout's origin is a fork of the
landing repository. The CI-per-item check uses the public Rust library function
`plangraph_cli::throughput::items_landed` to read the throughput ledger. The
function returns the latest complete 24-hour window and its distinct Keeper item
keys. The window includes its start and excludes its end, which can be up to two
hours before the check. The check counts main push workflow runs in that same
window and reports a blind observation if the ledger is stale or the day is
incomplete.

The close check reads the authenticated Keeper snapshot. Native run checks use
the spawner's local state on each host. Unreadable records make the sample
partial while readable runs still contribute findings. An unavailable run record
directory leaves the sample incomplete. When the train sample
has no proved landing, train age uses the checkpoint's first observation time.
