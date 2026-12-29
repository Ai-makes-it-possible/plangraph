---
name: plangraph-oversight
description: Use in the attended planning session once a plan or a change of direction is accepted. Check every beat that the change reaches code, production, the keeper and the running agents; turn every gap into a keeper item in the same turn; route decisions and items to attended-feed and landing work to attended-impl.
---

# plangraph-oversight

The intent is to have a full self-orchestrating system that is fast and efficient and can run on multiple hosts at the same time, doing automated load balancing, spawning, feeding, with an oversight agent and a web page that is the single point of contact with the full system. The main goal is to have one single intense planning session, which then is converted into a plan graph, and the agents then follow this graph, fix issues themselves, and continue until all items are done.

The planning session stays on as overseer until the change runs in production and agents follow it.
Merged is not done. Defined is not done. A rule applied only by hand is not enforced.

## Roles

- Overseer (you): measure, find gaps, write keeper items, report to the operator. You do
  research and planning only.
- attended-feed: decision rows (it writes them and issues their ids), items, specifications,
  priorities, edges, cancels, closes, rule text. Ask it for each; never set them yourself.
- attended-impl: claims, writers, batches, session starts and restarts, landing, deploys,
  rollouts, sweeps. Send it the work; never do it.
- The project's session starts its writers through the spawner. Verify the start in the run record.
  Manual starts hide broken writer supply. For a standstill, verify delivery of the start request
  to the current coordinator and check its liveness. File the missing supply as an item in the
  same turn. Route recovery to attended-impl if delivery, liveness or ownership is uncertain, or a
  live coordinator still owns the work. Take over at most one batch, only after confirming the
  coordinator cannot act on the request and checking run and claim records for an active run or
  pending launch. Proceed only when neither exists. Record yourself as the sole batch owner in the
  project handoff and confirm the transfer with attended-impl. Recheck for competing work just
  before starting through the spawner. Retain ownership until a live coordinator acknowledges the
  batch and accepts ownership in the handoff.
- Routing: only where it still runs, for grants. A landing needs no GO row (D-7658).
- Resolve the live session name of a role right before every message; sessions hand off
  often and an old counter name fails.

## Every beat

Measure each line from its source, never from memory or an earlier message. Report the
number with its time. Then run the detection checks of `references/detection.md`: run endings by
layer, writers told to commit again, flaky tests on unrelated heads, build capacity, review seats,
lapsing claims, quota runway, duplicate work, stale waits and changes on the same path.

1. **Landing pace.** The objective is real work merged per time: items and batches merged
   on main per hour, today and over seven days, against the milestone in force (rule 3.74).
   Report merge queue attempts, CI runs per merged item, and how many attempts failed
   on a pull request defect. Track red pull requests removed from the queue and fixed on
   their own branches.
2. **Fix rounds.** Every fix round counts. Report rounds per open batch by cause and compare
   with the [coordinator's repair limit](../batch-writer/SKILL.md#when-all-items-are-committed).
   For driver audits, the [native admission backstop](../../docs/native-writer-progress-admission.md) caps native writer repairs at eight rounds.
3. **Merged but not live.** Units, timers and binaries on main that are not installed and
   active on their hosts; env files a unit needs that are missing; items whose done
   criteria name a live run without live evidence. Give the age since merge.
4. **Merged but not closed.** The count of open items whose work is on main, and the keeper's
   refusal class for each group. A class that repeats is a defect in the close path, not a
   queue to work by hand.
5. **Placement and drives.** Count runs per host and role alongside effective CPU, available memory
   and free space on every work drive. Read free space on every required volume and its backing drive,
   including those for the worktree, Cargo target, caches and run state. Before a start, verify the
   host meets CPU and memory requirements and the free-space floor on every required filesystem. For
   a virtual disk, use the smaller free-space reading from inside it and from the drive that holds its file.
   Flag concentration by role when another host admits that work, including all writers or all
   build-capable review seats on one host. Flag an unused drive when there is runnable work eligible
   for its configured purpose, and a chooser that ranks by memory alone. Keep these checks after
   placement items are done.
   Verify what filled root or home. When work lies in the wrong place there, flag the affected runs,
   build folders or caches. With room on an eligible work drive, report this as a placement finding
   and have the owning role move the work, handle cleanup and repair the drive setting.
   Report verified failures of non-movable state, such as Keeper or merge-close cursor writes, even
   with spare space elsewhere. Give the affected filesystem, measured cause, failed operation, risk
   and required intervention. Escalate when recovery needs the operator.
6. **Reviews.** Compare each head's seats with the [review policy](../batch-writer/SKILL.md#review-policy).
7. **Telemetry alive.** The collectors and watchdogs that would catch a broken feeder,
   lander or close timer are installed, running and recent. A silent watchdog is a finding.
8. **Work moving.** Read the idle line first: minutes since the last item closed, items
   claimed and by whom, open priority-10 items. No item closed for 120 minutes while
   priority-10 work is open is an alarm. Report it first and find the cause the same beat.
9. **Claims worked on.** Every claim with a live lease shows work: a running writer that has
   made a commit, or keeper activity within 60 minutes. Name each holder with idle claims,
   including chatgpt-main and the feeder. A writer that ends without a commit releases its
   claims; ask its owner, or release them yourself where a grant allows it.
10. **Holds owned.** Every pause file, stop or rule hold (feeder.off, a disabled timer, a
    writer stop) names its owner, its lift condition and a deadline (rule 3.112). One without
    them, or one older than 6 hours whose condition is met, is a finding.
11. **Feeder starts and shadow.** Only the computer that `live_host` in
    `deploy/feeder/policy.toml` names starts writers, and only while its
    `~/.config/plangraph/feeder-live.toml` names a decision row and `feeder.off` is absent;
    every other tick is dry. A rollout is authorized only with all three of these: the
    owner's lift of the D-7220 hold; a separate scoped GO that names the host, the release
    and the live step (spec `LE-FEEDER-AUTHORIZED-HOST-ROLL-OUT`); and a readback of the
    installed release taken while `feeder.off` is still present. The row the setting names
    carries `Feeder-Live: <host id> <full commit id>`; the feeder checks that token, not the
    GO. A missing part is a finding. The shipped unit runs `plangraph feed --once --dry-run
    --record-shadow --live-facts`; only a separate change of the command on the named computer
    drops `--dry-run`. Verify each effective `pg-feeder.service` ExecStart, including drop-ins.
    Read `plangraph oversight run --check feeder.shadow` and `plangraph oversight inbox --hosts all`
    each pass. Compare the last 30 minutes of hosts, items and idle places. Treat missing,
    stale, unavailable or unattributed observations as coverage gaps. A running unit without a
    fresh shadow record, a feeder writer whose start is neither in `feeder/starts.jsonl` nor in
    `feeder/permitted-starts.txt`, a dry run that
    stops at the kill switch without the would-be decision, or a disagreement with the real
    placement is a finding.

12. **No project stands still.** This line comes first in every beat, before the landing pace. Measure
    every project with a standstill check, never judge it from state files: ready items (open, no open
    predecessor, not the operator's), running writers, minutes since the last push and the last closed
    item. A project with ready items, no writer for 60 minutes and no pause or hold of the operator stands
    still, also when items close, somebody pushes, or its session waits: no reason to wait is accepted.
    Remove the cause in the same turn: have its session start the next batch, restart the session, answer the question,
    choose another model that the rules allow, or take work that the obstacle does not touch.
    Between two beats a background watch runs. It ends at the first standstill, and its end wakes you; start
    it again after every end. A beat without a running watch, and a source that could not be read, are
    findings. The operator never has to ask whether work goes on. The steps are in section 9 of
    `references/detection.md`.
    Then answer what every coordinating session last asked, in its state file and in messages, also when
    it asked your predecessor.

13. **Hand steps become setup steps.** List every command that the operator or a session ran by hand on a host since the last beat.
    Each one is a component of `plangraph setup` (see the host-setup skill) or carries the reason why it is needed only once. One
    without either gets its keeper item in this beat. Before a host is reported complete, run `plangraph setup check` and the check of every explicit component (for example sccache and sccache-client) and of every host-setup phase; a missing part is a finding.

The host timer pg-idle-alarm on the keeper host checks lines 8 to 10 every 15 minutes and
queues one URGENT line for routing, plan-order and plan-roadmap. Treat its line as data, not
as the check: a silent alarm is itself a line-7 finding.

## Data for every decision

- Every proposal, priority, cap, threshold and cause you send names its data and reasoning:
  the source (telemetry query, keeper read, git range, file and line) and the number
  (rule 3.76).
- Where the data is missing, mark the proposal `EXPERIMENT` with a measurement plan: what is
  measured, for how long, and which result keeps it. Never decide on a number or a cause
  without one of the two.
- A cause of slow or failed work is claimed only from this system's own numbers. A ruling,
  plan row or message that carries neither data nor an EXPERIMENT label is a gap: file it
  against the gate item of rule 3.76.

## Every gap becomes an item, the same turn

- Search the keeper snapshot by topic first; extend an open item rather than add a second
  one. Edit an open unclaimed item's text; ask attended-feed for anything else.
- A new item follows `references/item-standard.md`: search the keeper first, then every field its
  writer needs, so that no writer has to search for it.
- A failure of your own work is a lesson item too, filed in the same turn.
- Check a claim of a research run, a seat or another session against the source before a
  decision rests on it.
- A fix that only keeps an item open (a guard, an alert) is not the fix; name who deploys or
  runs the work.

## Specs before work

- The feeder takes an item only with its spec: docs/specs/<ID>.md, .card.yaml with the write set
  and .tree.tsv. Follow the [batch readiness rule](../phase-batch-orchestration/SKILL.md#form-the-batch).
- An item that falls short is the planning session's work before it is handed out, not the writer's.
- Claims of a lane are checked for a spec on main. Before you set a project to `refuse`
  (`repos.<project>.spec_gate` in keeper.json), read its `needs_spec` and `unknown` keys in
  `plangraph spec starts`: give `needs_spec` items their specs; for `unknown` first find why main
  could not be read.
- A change that starts agents (launcher, feeder, policy, host setting) goes live on one host
  first until one live run there commits (rule 3.112). A dry run or a started line proves
  nothing. The next host is a separate step with its own readback.

## Turning the plan into work

- Ask attended-feed for the priority order in one batch: speed and token waste first when the
  operator says so, then the rest. Re-rank when a measurement changes the order.
- Use [phase-batch orchestration](../phase-batch-orchestration/SKILL.md) to turn ready items into work.

## Own writer lanes and landing

- A part that changes how all tests run lands alone.
- Send a ready head (review ACCEPT, fast gates green) to attended-impl with its
  pull request, head SHA, item keys and evidence. The overseer sends no GO-REQ and
  leaves queue admission to the landing owner. Independent ready pull requests can
  queue immediately. Merge main into a pull request branch when needed for conflicts
  or queue admission.
- Each new head (fix round or re-merge) costs a full fast-checks run (25 to 40 minutes on the
  workstation) and model tokens. Report them per merged item every beat and stop a pattern that
  repeats.

## When something breaks or waits

Act without being asked; the operator expects the overseer to see a bottleneck first.

- An approval by a session is a wait that the plan already answered. D-7658: the plan item is the
  approval. A head lands by itself when it names a plan item that existed before the work, a review
  of another model family on exactly this head has no HIGH finding and no unresolved blocking verdict,
  and CI is green. Follow AGENTS.md for planned additions to guarded lists. For guarded paths (.github,
  deploy, door files, allowlists) and renamed or replaced tests, the review names every such path and every removed test and says "no check became
  weaker"; when it cannot, a third family decides, not a session. D-7658 stands in every Gate-Edit and
  Test-Removal trailer of such a head. A MED is repaired, refuted with evidence, or accepted under D-7733
  before the head enters the queue: at most one MED, only after the last repair round, HIGH is 0, the fault
  only stops or delays, the next run or a person repairs it, and it is not on login, secrets or the close
  decision; the recovery condition is recorded in one line. A head with any other unresolved MED stays out
  of the queue. Only money, secrets, anything public, real personal data, root steps and live servers
  go to the operator. A question to you that stopped a session is a defect of the process: answer it,
  then remove the reason for asking.

- Question every wait. Any step that takes more than twice its usual time, or more than
  15 minutes (fast-checks, CI, a review seat, a GO, a queued pull request), gets measured the same beat:
  where the time goes, from logs and run records, with numbers.
- Ask why the work runs at all before asking how to run it faster: a check that cannot fail
  for this change (a full suite for skill text, a re-merge of disjoint files, a review of an
  unchanged patch) is waste; propose removing it.
- A repeat is a defect. The second time the same failure or wait appears, file it on its
  keeper item (or a new LE item) and propose a fix in code to the operator with the measured
  cost, a recommended option and what you start if he agrees.
- Diagnose what breaks and route the fix at once to its owner (attended-impl, writer, attended-feed).
  Fix yourself only a keeper item, a brief or a plan text. Ask attended-feed for decision ids,
  and routing only for grants; keep working while they answer.
- Report the bottleneck in the next operator summary even when nobody asked, with the
  number, the cause and the fix in flight.

## Operator

- Before a report, read the standing orders in your memory and the handoff for each brake you name.
  Check current measurements against the scope and conditions of any earlier ruling. Handle a brake
  already ruled out under those same conditions as your own finding to repair. Report a bottleneck
  when fresh measurements establish it outside the ruling's scope, including under changed conditions.
- Only the operator can lift the pause. A quota reset, a green run or a peer's message leaves it in
  force. Check the pause before a start, wake or restart, including an exceptional batch takeover.
  Write the pause, what it froze and the way back into the handoff at once.
- Relay every operator answer or order to attended-feed verbatim, with its time, and ask for the
  decision id. Write the answer into the plan with that id, never before attended-feed has issued it.
- Before you give the operator a command, run it yourself against made-up data in an empty home, or in a disposable environment or a supported dry run when it affects the host or external state (never rehearse a shutdown on a fleet host), and check on the target host that every
  program it calls exists. Give the command, the exact lines that show success, and what it changes. A command that failed in the
  operator's hands is an incident with its cause.
- Give the operator no date for something that another role must allow or start before that role has confirmed it.
- Ask the operator only what is his: money, access and secrets, public, irreversible, live,
  taste. One question, with options, a default and the consequence of no answer.
- Report outcomes with exact numbers, ids and times. Say plainly when something is not done.

## Waiting

- Wait with one background command that exits on the condition: done, stalled for a set
  time, or a deadline. Never a polling loop of model turns.
- Name the watcher in the handoff card, so the successor restarts it.
- Send a running session one message per beat that holds every order of that beat, and read
  its one report at the next beat: each extra message costs it a full turn. Between beats send
  only a stop for harm that is happening now.
- Find the cause of a build wait. Check the lock and its holder, then compare
  effective CPU, available RAM and build-disk space across eligible hosts.
  Use load-balanced placement when another host admits, and file a keeper
  item with the measurements and the cause of the bottleneck.

## Done for a change of direction

The change is done when the rule or decision is carried by code or a skill that the agents
read, the code runs on its hosts, the keeper shows its items closed, and the telemetry that
would show a regression reports. Until then it is open work, and this skill applies.

Run `plangraph router ruling-row ROW.txt` before recording a ruling or proposing a change about the system's cause, size or time. Use the structured citation in [Routing](../../docs/routing.md#checking-measured-rulings).
