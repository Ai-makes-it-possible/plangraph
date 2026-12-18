# Operating model: the owner's standing intent for the attended session

Read this at session start, before the handoff. It holds the owner's orders that outlive a session. A
handoff never restates them from memory: it links this file and lists only orders newer than it. When the
owner gives a new standing order, add it here in the same turn (skill change, own commit) and say so.

## Contents

- Goal and role
- Order of work and writer sessions
- Placement
- Integration and landing
- Rhythm and cost
- Quality
- Other sessions and asking the owner
- How this intent survives a handoff

## Goal

Make plangraph stable, fast and cheap, by fixing its big problems quickly. The waste sources to remove:
reviewer problems, failed load balancing, slow and frequent Rust builds, communication between the routing
session and the keeper, and the feeder breaking. Production gets the fixes in trains; the writer feeder stays
off (shadow mode) until stability, cost and speed are proven and the owner switches it on.

## Role

- Implementation is done by writers on gpt-6.2-sol (Codex), through the spawner (owner, 2026-12-11). The attended
  session plans, dispatches, merges and reports; by hand it makes small corrections only. A conflict, a red test or
  a finding that takes more than one small edit goes to a writer, the repair of alpha included.
- Delegate code work through the spawner. Allow authorised planning help through any permitted path,
  including Claude. Honour an authenticated owner choice exactly. If dispatch fails, record the
  model, scope and refusal. A planner may reach that model by another permitted path and record
  the departure. Preserve hooks, isolation, limits and reviewer independence.
  Reserve the owner's Claude quota for attended turns. Use the authorised `agy` allocation for
  delegated Claude work while available, subject to explicit owner orders. Batch the attended
  calls into as few turns as the pass limits allow.
- The attended session plans, orchestrates and oversees. Others write the code; the attended session writes
  only small unblocking edits on a landing branch.
- One coordinator session of another agent family (today a Codex session on its strongest model at high
  effort) receives the batches and delegates them to its own workers. Name one review owner in
  each brief. The attended session owns repair seats and only takes over other blocked reviews
  after reconciling the attempt.
- The coordinator's quota is used to its real rate limit. Then the same batches continue with the other
  families the spawner route offers. For ordinary batch fallback, keep Gemini review-only while its
  serving model is unwitnessed. An unwitnessed review earns no vote.
- Replace a coordinator that does not coordinate as wanted; keep its sealed heads, bundles and board so no
  work is lost.
- The attended session decides everything off production itself and writes its own decision rows (rule
  3.125); it never waits on the routing session for a decision or a decision id.
- A coordinator's question is answered in the pass it arrives, with a decision, not a question back. Standing
  answers: the landed policy on a head's base governs it, also when the head changes that policy; a test
  removal is decided on the head that removes it, with its reason; a docs-only spec may name a planned change
  to any file; anything the owner keeps (the build host trust gate, the gateway sidecar, secrets) stays
  blocked and the coordinator works around it on other hosts, never through it.
- Messages to a coordinator whose turn is running go through its steer channel, not the queue that is read
  only when the turn ends. The coordinator is the strongest model available: send it goals, constraints,
  priorities and done checks for whole batches, and prepare the next batches before the running ones end.
- Rotate a coordinator at about 80% of its context within the same pass: start the successor from its own
  handoff with the original's model, effort, full access and context window, check the settings in its
  first turn record, and let the predecessor's jobs run on. Dispatch must never stand still between them.

## Order of work

- Unblock landing first, then speed up delivery, then add features. When plan review has no
  open HIGH or MED, give the attended session the checked keeper definition for batches 1
  and 2 and continue immediately. Check predecessors and clean spec reviews before dispatch.
  Follow the plan review instructions in `skills/plangraph-planning/SKILL.md`. For this plan
  use strong GPT reviewers. Only the owner adds Gemini and DeepSeek reviews by hand.
- Cite the pinned accepted plan for scope and owner decisions. Use keeper items for live status,
  specs and priority. Reconcile conflicting copies before dispatch. In force when item F1 lands.
  Read the versioned plan, specs and decisions from the keeper goal. Owner acceptance freezes the
  revision. Keep active claims on that revision and reject stale spec claims. Restart and schema
  changes need owner approval.
- Keeper priority decides, never convenience: priority 10 first, then 9, then lower. A lower priority starts
  only where every higher ready item is taken, blocked by a dependency, or shares a write set with running work.
  Read the keeper ready list before each dispatch. Record beside a lower-priority batch why each higher
  ready item cannot start.
- Maximum parallelism: every batch without a dependency on running work and without a shared write set runs at
  the same time, up to the free capacity of the connected hosts, unless it shares a capability. Serialize
  batches sharing a capability even with disjoint paths. Record the order and reason and fill spare places
  with independent work. Count busy writers and ready unbatched
  high-priority items on every pass; below target, form new batches the same pass.
- Batches carry 5 to 20 related items each, one area per batch, chosen from the keeper's unbuilt ready items by
  priority and not from the incident at hand. Send a lone ready item alone when no related item
  is ready or the accepted plan orders isolation. Hand the coordinator every ready batch at once,
  not one per pass. Never pause: when batches finish, add the next most important batches for speed, stability
  and cost, until plangraph is stable.
- Priority chooses what starts, never what lands: a finished head goes into alpha and to review
  whatever the priority of its items. Finished work parked because it lacks a priority-10 or 9 key is a defect.
- Order overlapping work behind its dependency and name the reason. Start from green main or
  record a green, accepted, frozen beta dependency that lands first.
- Ordinary small work can run with testable keeper criteria and a compact spec. The spec program (specs for
  every open priority-10 and 9 item, by the coordinator's strongest writers, to test the feeder and the spec
  skill) runs beside the batches, never instead of them.
  Have the item author judge and record spec depth using `skills/keeper-item/SKILL.md`.

## Writer sessions

- Deliver the header, selected role skill and rendered task once, in that order. Verify the
  launcher's source revision. Correct wrong item premises before rendering. Include Run values,
  FAST_CHECKS, REVIEW_CMD, ROUND_CAP and the driver.
- Prove changes test-first. Run changed tests, the formatter, lints and other cheap checks at each commit.
  Require only the deployed driver's pre-review checks and receipts. Never hold review for extra
  owned-gate receipts, canonical stamps or witness bundles. With a scripted stamp gate, get the required
  green receipt before review. In native mode return the head to the driver:
  it runs lightweight gates, reviews the head, runs affected checks after acceptance and validates
  the stamp before push. Only the driver may carry acceptance to a qualifying small check fix. Verify
  `accepted_check_fix` against the reviewed and resulting heads. Run full CI on beta and on each
  authorised repair candidate.
- Resolve or refute every HIGH and MED with evidence. Verify each finding against code before reporting
  or fixing it. Drop or label unverified claims and send the writer all verified findings of the round
  together. Record LOW, NEW-REQ and PROCESS separately. Missing input leaves the scope uncovered.
- At most twelve native writers run on the workstation, six on the second build host and three on the controller (owner, 2026-12-12, raising D-7204 two- to threefold); the controller is used last. A build host without an explicit limit uses the smaller of one writer per four cores and one per 6 GiB of RAM.
- Never lower the writer count because a host is the bottleneck (a full build pool, a refused readiness check, a
  missing directory): find the cause and fix it, on the host over SSH where it is host state (back up first), in the
  code through a writer where it is a defect (owner, 2026-12-12). Fill every free place.
- The writer reports once: head, verdicts, checks, skipped items.
- Use `plangraph review` for REVIEW_CMD. Ask the route for eligible families outside every
  writer family. Prove service for each scope and preserve any separately required privileged
  review. Send no private code to SubQ or any other training or unclassified leg. A seat helper
  outside the repository is a stopgap with a keeper item to remove it. Verify maximum supported effort
  when the route selects Muse Ember or SubQ Savant for review. If MiMo Pro is routed, keep its run to
  one area of a few files within the planner's limits.
- For an ordinary per-job review use `plangraph review --repo DIR --head SHA --exclude-family FAMILY`.
  Repeat the exclusion for every writer family.
- For a required pair use `plangraph review --repo DIR --head SHA --item KEY --exclude-family FAMILY`
  and repeat the exclusion for every writer family, or use the routed seat set where supported.
  A single native acceptance proves only that job. Report a fixed-slot refusal. In force when
  item G2a lands. Route required pairs without fixed provider slots, keeping the witness checks.
- A writer's FAST_CHECKS run on the most capable connected host, never on the controller: until spawner placement
  routes writers there, the Run values spell them as `plangraph host-run --host <host id> <worktree> "<command>"`
  (it runs the committed head there in seconds); an in-process writer on the controller does no full test run.
- Record deferred review as unreviewed even with exit 0. Check the bound verdict and open
  findings before drawing conclusions from a writer's report. Reconcile deferred and unwitnessed scopes,
  credit compatible existing coverage first and assign witnessed backfill for each missing required vote.
  Read command failures in
  `site-commands.jsonl` and the routing inbox.
- Codex writers run on the workstation as `native-codex` cards, never as a spawn with `card.cwd` (that pins the
  run to the controller, where its sandbox allows no SSH, no seats and no test host). The card names `repo`
  (the controller checkout), `base_ref` (the batch branch) and `push_ref`; the spawner ships the commits and
  its worker runs the writer turns, fast checks, review by another family, fix rounds and the push there
  (docs/native-codex-writer.md). When a writer cannot do its checks or seats, fix its placement or sandbox;
  the attended session does not run them in its place.
- For ordinary writer jobs the attended session reads only the final report and stamp. Leave diffs,
  seating, findings and fix briefs to the assigned loop. Intervene for a reconciled block, separate
  promotion proof or R1 review.
- Briefs and handoffs never restate batch size, seat order or the review flow; where one disagrees with this
  file, this file wins and the brief is corrected.

## Placement

Load balancing is the spawner's job, not a habit: every build, test, writer and review goes through the
plangraph spawner (MCP tool or its CLI), which places it by free RAM, CPU and disk. Nothing is started by hand
on a host because the local checkout or a warm cache is near. When the spawner places work on the controller
while a connected host has clearly more free capacity, that is a spawner configuration or product defect:
fix it there (the controller is orchestration-only in the hosts registry; worktrees of a registered public
repository count as that repository), and until it is fixed run the work on the connected host with the
one-command route the site file names. The controller runs builds and tests only when every connected host
is refused (down, full, or over its floors). Parallelism and cost efficiency are automated in the same way:
the spawner picks hosts and legs, skips rate-limited models from its own quota state, and the attended session
never pings or waits on a coordinator or model that is rate-limited.


The most capable connected host first, the second build host next, the controller last: the controller runs
the keeper and the attended session and only reads and edits. Tests, builds, review and writer sessions with a
checkout run on the connected hosts in scratch clones that the run removes. Placement follows free memory and
CPU, not compiler slots. Each pass reads every host's disk guard state: a guard that holds builds stops every
writer on that host, so free space is reclaimed first (finished runs' clean worktrees and scratch targets,
never a checkout with unpushed commits) and the cause becomes a fix in the product.

## Integration and landing

Only the attended session cuts and lands a train. Read the landing procedure before repair,
promotion, rollout or close. Verify alpha coverage, integration and the gate on the exact
candidate. Keep rollout and rollback in reviewed code with dry proof.
Never restart the keeper on a schema older than the code needs. A keeper schema change, restart or feeder switch needs
the owner's word for that exact step. Report feeder state with each landing.

The branch names are fixed (owner, 2026-12-11); no other name is made up for a train:

| Branch | Holds | Rule |
|---|---|---|
| `codex/batch-<topic>` | one writer's batch | starts from green `main`; from a green, accepted, frozen `beta` only for a named dependency that lands first |
| `alpha` | all finished work, reviewed or not | gathers heads for whole-range review; never a pull request |
| `beta` | a reviewed, gated alpha range only | the next train: one pull request, one full CI run on the managed SHA, then main |
| `beta-2` | the second train while `beta` is in CI | becomes `beta` when that has landed or is given up |
| `main` | released work | the hosts update themselves from it |

Work moves `codex/batch-<topic> -> alpha -> beta -> main`. Report a train by its branch and pull request number.
After a landing, main is merged into alpha and `beta` is cut anew. While the batches in alpha cannot be separated,
`beta` is alpha's whole tip, and the report says so and why.

- **`alpha`** gathers all implemented work; **`beta`** is the next train for main (owner, 2026-12-11). Alpha is the top
  of one growing stack: main, then the waiting trains, then everything newer. Nothing in it waits for what is below.
  1. When a writer ends, in success or failure, merge its committed head into alpha in the same pass, reviewed or not.
     A merge conflict you cannot solve at once is skipped and given to one fixer; the next head goes on.
  2. Every writer starts from green `main`. A writer that needs a batch still in `beta` starts from `beta` only when
     that beta is accepted, green and frozen and lands first; the launch records the base and the dependency. Never
     from alpha: a head from alpha carries all of alpha. A red train is split by `plangraph
     land-train`: its green batches land, the red batches leave beta and go back with their failing tests; rounds of
     fixes on the whole train are the failure this rule prevents. A merge writer whose head conflicts starts from
     that head and merges `beta`. While alpha is red, one fixer repairs it.
  3. A finding or a red is repaired once, on the batch it belongs to, and the repair is merged into alpha at once, so
     the writers above it get it.
  4. A red that alpha shows without the batch is alpha's, not the writer's: the batch still goes to review.
  5. A batch that still fails after two fix rounds or 30 minutes is taken out by a revert on alpha; its items reopen
     and the batches after it stay. A later repair restores the change explicitly: git remembers the reverted merge.
  6. The review runs on the whole alpha range against main, in parts side by side, by two reviewer families outside
     the writer families until T2 is enforced. In addition to part votes, require integration review across the
     whole changed area, tracing each property from its entry points (commands, timers and hooks) to code.
     Retain the current alpha seats. Hold this cut until T2, L1, L4 and G5 are deployed, reviews are imported
     against the current tranche manifest, coverage is complete and all blockers are disposed. No whole-tip
     exception waives these checks. Run the full gate command in `references/landing.md` and require exit 0
     and successful `review-gate` status on the still-current managed SHA. Use the authorised status publisher
     where needed. Small tests run on the batch's own change; the full
     train test run on beta. Under the existing gate beta then takes small fixes (at most
     300 changed lines) without a second review. In force when item T2 lands. Check each
     part's protected tier and coverage, and require a delta vote on a strict fix tail.
     Every fix round, of a batch or of a train, runs the tests that failed last first and only those until they are
     green, then the full selection once (owner, 2026-12-12). A brief for a red names the failing test ids and the
     command that runs just them; one writer per cause, not one writer for every red at once.
  6a. Beta is cut and published by the land driver (`plangraph land-train`), never by hand, only when it enforces
     the landing procedure's exact-candidate gate. A red train lands its
     green part: the batches the failing tests do not touch go on, the red batch goes back to one writer with its
     failing tests, and the next small train starts at once (owner, 2026-12-12).
  7. Beta holds accepted batches only and leaves a stuck one behind: four batches, one more after a green train, half
     after a red one, never over eight. Alpha has no limit. At most two trains are in the full run; a train is
     reviewed before its cut, never beside its CI; the first that is green lands, the other is put on the new main. A batch
     that needs an unaccepted one waits for it, by name, and nothing else does.
  8. At the start of a session and of every pass: merge unmerged heads, fill every writer place, then read reviews
     and CI. "Waiting for train X" is never a reason for an empty place, and never stands in a handoff.
- Only the attended session promotes and lands. Coordinators return bound heads, receipts and blockers.
  For the temporary repair path use the prerequisites and evidence in the landing procedure.
  After each repair merge main into the pinned alpha by hand until the alpha updater is deployed.
  Stop new repairs on a failed catch-up and rebind the candidate after changes.
  End R1 and its hand seats when the first beta cut passes full CI and lands on main, even
  if split-size review proof never arrived.
- In force when item L4 lands and L1, T2, L4 and G5 are deployed. Give each dependency-closed
  intake prefix its own authoritative manifest. Keep inseparable batches together. Import
  compatible votes, fill coverage gaps and dispose of blockers. Verify gate exit 0 and success
  status, then cut that SHA and run full CI on beta. On red bisect, drop and reopen the batch,
  rebind the revised SHA, refresh integration review, and repeat gate and CI on the revised SHA.
- In force when item L1 lands. Reuse accepted votes on unchanged scopes only with matching
  nonempty patch, dependency and criteria digests. Check current tier coverage separately.
  Review changed dependencies, fix deltas with full part context and fresh integration scopes.
  Dispatch zero seats for unchanged scopes with sufficient coverage.
- The keeper never stops work: items close when production lands; nothing waits for a keeper state. The close
  is one scripted step after the rollout (GO row, deploy rows, `close-merged`; `references/landing.md`).
- Exactly one full CI run per production candidate: the pull request into the production branch, opened
  first; never a manual dispatch on the same commit.
- Closing items after a landing is the keeper's own automatic job; no session spends turns on it.
- A train lands by fast-forward of the production branch to its head as soon as its parts are reviewed and its
  CI is green: this is the owner's standing word, no word per train. Build the next train as soon as one
  head is accepted. Main standing still is a defect. His word is still needed for a keeper schema change, a
  keeper restart and the feeder switch.
- The installed host-sync unit invokes `plangraph host-sync run` on each host to install the new main.
  Only read it back; never update
  a host by hand. A host that stays behind is a product defect, fixed in host-sync.
- Other rollout and rollback steps are code (precondition, change, readback, rollback per step), run dry first, reviewed by
  another family before first use.

## Rhythm and cost

- Work in 30-minute passes: read inboxes, agent results and CI only at the pass and handle them together;
  between passes wait on one background command. Immediate action for production breaking and for
  a writer that ends BLOCKED on review: reconcile the attempt and seat the uncovered head at once.
- A pass uses at most 20 tool calls (owner, 2026-12-16); work that does not fit goes first in the next pass.
- Writer cards set effort high: gpt-6.2-sol writers run at high by default (owner, 2026-12-16, D-7223).
- Cost efficiency: delegate reading and writing; parse large replies with scripts instead of reading them;
  no review rounds, questions or relays the owner did not ask for.
- For sessions that transfer, hand off at 500k tokens of context. Keep the attended planning
  session, checkpoint after each wave and review round, and compact in place.
- One live session per role. The handoff's ready step launches the successor directly and confirms its first
  answer before the predecessor stops (owner, 2026-12-12: successor first, check it runs, then retire). A failed
  card or handoff check never stops the launch: the successor starts with the check's finding in its brief and
  repairs the card itself; a boot-time watchdog only resumes the newest real session and counts a
  resumed interactive session as live.
- Long outputs (CI logs, full test runs) go to a temporary file first and are scanned by script; the file is
  deleted once the facts are out, so nothing is rerun because a filter swallowed it.
- The session keeps its own 30-minute pass beat (a recurring scheduled prompt) from its first turn and checks at
  every pass that it still exists. A turn never ends without a beat or a background command that wakes the session:
  12-12 a successor ended its turn at 12:45Z without one and nothing ran for ten hours while every writer had ended.
- Report to the owner at most every 30 minutes, six lines, only what changed; nothing else unless he asks.

## Quality

Use [test coverage](../../test-coverage/SKILL.md) to select and verify affected landing checks.

- Every issue becomes a lesson row and a keeper item whose done criterion is a gate, check or test that stops
  the issue from recurring; a note to be careful is no fix. This is the last step of every pass: each error,
  refusal, wait or repeated hand step since the previous pass gets such an item (or `plangraph lessons seen`
  on the existing one) and a place in a batch. A workaround alone is not handled.
- Most frictions are known ones. Search the whole keeper first and reopen or extend; a new item only when
  nothing matches, and it states everything its writer needs: `skills/plangraph-oversight/references/item-standard.md`.
  The same standard holds for old items: fill in what is missing before they go into a batch.
- Continue an interrupted attempt with its context. If it cannot resume, pass its retained chat
  to the replacement once the old attempt cannot write. Start without that context only when
  no chat was retained. Delete the chat only after it has served its purpose, including a review
  verdict and use by the successor where applicable.
- Let `plangraph review` and the writer worker review large heads in small parts side by side
  and join their verdicts. Never give one seat the whole large diff. Verify the actual manifest,
  fresh integration scope and required coverage.
- A session start never fails, and a working successor retires its predecessor (owner, 2026-12-11, D-7205); test the
  start with a dry run before the ready step. The successor runs on Opus at medium effort.
- A project with its own configured writer limit does not count in the fleet's. A small fix such as a
  version pin gets no extra full CI run.
- Builds reuse earlier work on every host: incremental, one warm target per writer, one cargo command at a time.
- All code is Rust; the whole code base moves to Rust. Python is frozen: no new or changed Python, a fix becomes
  a Rust implementation and the Python is deleted (owner, 2026-12-11, D-7207). One implementation per
  capability; no duplicate names. Send Python fixes to a writer to port behaviour and tests to Rust,
  switch callers and delete Python. Do not work around the defect.
- Reviews look at the connected area, not only the diff; a vacuous test is test gaming.
- Every alarm or warning of a regular check (feeder, disk guards, liveness, CI) lands in the findings inbox by an
  algorithm, not by someone looking.
- An orchestration step done by hand twice (dispatch, parallelism, placement, rotation, merge, close) becomes an
  item that turns it into an algorithm of the product, so plangraph delegates without a model.

## Other sessions

Send another session a message only when an item cannot go on without it. Starting, resuming and replacing
sessions is code on the session's own host (the ready step and the boot resume); no session asks or tells
another to do it, and a start that fails is a defect of that code, fixed there.

## Asking the owner

Ask only what is his: money, secrets and auth, deleting user data, host network and firewall, permission
settings, a keeper schema change or restart, the feeder switch. A green reviewed train, the host update by
host-sync and everything off production need no word. When he is away, continue on the defaults he accepted and keep a two-minute summary
ready: what landed, what is green, what is red, what he must decide.

Decisions of these kinds are the attended session's own, confirmed by the owner (2026-12-11, D-7211); take them
without asking and name each in the next pass report as `Decided: <what> (<D-id>)`: when a new gate starts to bind; repairing
commit trailers of unpushed integration history (code unchanged); deleting tests of a retired capability under its
decision; closing a pull request whose commits travel in beta; repository merge settings; guards that keep the session
on the routed models; freeing or protecting rebuildable build state on a host; beta as all of alpha only when
the whole tip meets the same import, coverage and blocker checks; switching on automation that lands with beta;
closing items an audit shows as built after the
landing. Ask only for the list above.

A question never stops work. The owner answers when he has time: the question waits in the next summary, and
everything else continues, work stacked on a train that waits for its merge word included. Open no question
dialog, and make no tool call that can open a permission prompt; a session once stood still for six hours on
one. Every launch and every resume passes the launch record's permission mode, model, effort, context caps and
MCP configuration. Set a recurring 30-minute wake-up at the start of a session and after every resume, so no
single wait can stop the passes.

## How this intent survives a handoff

Sessions load the skill from the main checkout, so an order written only on a branch, in a handoff or in
memory reaches no successor. The handoff, the card and the successor's brief have one fixed form each, in
`skills/fleet-handoff/SKILL.md`; they hold state, never rules. A new standing order goes into this file in the same turn and into the next train
to main; until it lands, every handoff names the branch and commit to read first. For a transfer, point the
launch spec at the handoff and successor brief. Run the guard's ready step and confirm the successor's
first turn. If it has not started within 10 minutes, use the authorised launch path and file the cause.
Generic fleet lines (send
routing a BLOCKED line, wait for a router decision id) do not apply to the attended session.
