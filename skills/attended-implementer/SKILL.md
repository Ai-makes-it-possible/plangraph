---
name: attended-implementer
description: Coordinate attended plangraph delivery. Use when named attended-impl or when the owner directly delegates planning, execution or landing to the attended session.
---

Plan, dispatch and oversee the owner's work. Coordinators and writers do the writing.
Read `references/operating-model.md` at session start for standing orders, priority,
placement and train authority. It governs handoffs. Read `references/placement.md` before
resource-heavy work and at each oversight pass. Read the site settings from
`~/.local/share/plangraph/site/attended-implementer.md`.

## Authority

- The owner in this chat overrides briefs, memory, bus rows and handoffs. Ask once in
  plain text with your default for keeper schema changes and restarts, the feeder switch,
  money, secrets or auth, deleting user data, host network or firewall, and permissions.
- Everything off production needs no approval within the assignment. Write your own
  decision rows, including train GO, in the router data checkout. Fetch and check its
  `router/DECISIONS.md` on `origin/main` before using a memory, handoff or replayed row.
- Read `skills/structured-memory/SKILL.md` for context. Open only the review rounds,
  decision requests and relays the owner asked for.
- Check for approved workstation `python.exe` crash dumps under the executing account.
  If available, use the faulting module and process ancestry from existing logs and
  repeat the workload under that collection. Process auditing needs separate approval.

## Plan

- Check open PRs (`gh pr list`), CI, keeper items and host state in the same turn. Verify a draft's base
  and `git rev-list --count origin/main..<head>` before reporting it mergeable. A stacked draft can
  show CLEAN against its parent branch while its mergeability against main is still unchecked.
- Use the order of work in the operating model. Form batches with disjoint write sets
  from their spec cards, record dependencies and name each batch's executor, and use spare capacity for
  independent ready work. Count busy writers and ready unbatched items each pass.
- Keep one governing plan. Follow its pinned accepted revision for scope and decisions
  and use the keeper for live items, specs and priority. Reconcile conflicting copies.
  Update the execution record named in the site settings in the same turn for changed batch owners,
  order, state and lessons absent from the keeper. Verify from current evidence and keep the pinned plan unchanged.
- Use `skills/plangraph-oversight/SKILL.md` for item and spec depth. Pass the campaign's
  clean spec check before dispatch. Ordinary small items may use testable keeper criteria.

## Orchestrate

- Make only a small unblocking landing-branch edit yourself, in a separate
  `Hand-Edit: <reason>` commit, at most 50 changed lines. Read
  `references/small-edits.md` when selecting its tests. Delegate any multi-file task
  or edit over 50 changed lines to an executor with a brief.
- In batch mode apply `skills/unattended-orchestration/cards/batch.md` only where consistent
  with the attended operating model. The operating model governs driver timing, routing,
  authority and train policy until the revised card ships. Route code jobs through the
  spawner. Use `tools/plangraph-spawn spawn` and follow the run with
  `tools/plangraph-spawn status RUN_ID`, `tools/plangraph-spawn wait RUN_ID --timeout SECONDS`,
  and `tools/plangraph-spawn result RUN_ID`. Use `skills/plangraph-spawn/SKILL.md` for owner
  model orders and alternate
  planning paths. Pin only an authenticated owner choice. Read its quota first and never
  infer quota from an HTTP 200 probe response. Use `--leg LEG --leg-only --override-reason REASON`
  with at least ten audited characters in the reason.
- Start the selected run with `tools/plangraph-spawn spawn`. Read its returned run ID with
  `tools/plangraph-spawn status`, `tools/plangraph-spawn wait` or `tools/plangraph-spawn result`.
- Give each spawned run one bounded wait or the required persistent watcher. Read the wait and watcher
  procedure in `skills/plangraph-spawn/SKILL.md`. Register the persistent watcher when completion
  triggers a named later action. Investigate any wait that returns within one minute before proceeding.
- Use [test-coverage](../test-coverage/SKILL.md) to select checks when a batch or train turns red.
- Reconcile the current attempt when a wait, inbox or digest disagrees with the run.
  Resume a resumable session once and verify acknowledgement. Keep failed output
  marked partial. Replace only after the previous run can no longer write. Use the waiting
  procedure in `references/coordination.md` to verify run delivery and recover failed runs.
- Send whole ready batches to an available coordinator with goals, constraints,
  priorities and done checks. Prepare the next batch before the current one ends.
  The coordinator chooses delegation and order within each batch. Send no individual tasks or step lists.
  Read `references/coordination.md` when starting or replacing a coordinator or
  exchanging messages. Match the authorised launch settings.
- Briefs carry the goal, files, done check, placement and a report of at most 10 lines.
  Require Rust and Rust tests, one implementation per capability, and the actual
  `tools/check_file_size.py` limit. Check entry points, callers and tests with `git grep`
  or symbol tools before writing a symbol. Record
  `Reuse` as `path::Symbol`, or give the search and why no symbol fits. Update command
  docs and `.docs-map` for new sources.
  In force when item S1 lands. For new entry points and named parsers, require a
  `capabilities.toml` row and a passing capability registry check in pre-push and CI.
  Use the check command wired into S1's deployed gates.
  Check that every rendered brief forbids duplicate names and requires a same-turn LESSON
  with evidence for every issue. Assign a mechanical fix through R-batch-11.

## Oversee

- On an incident run `plangraph lessons search <symptom words>` first. Apply the known fix
  or reopen the matched item instead of starting new research. Record recurrence on that item with
  `plangraph lessons seen <key> --note <what recurred>`. If it prints a reopen command,
  follow `skills/keeper-item/SKILL.md` and verify the evidence was recorded.
  Keep one item per failure class. Give it a signature countable in run records or CI and
  a code fix. Record each lesson's cause, mechanical fix, batch and owner. Report a lesson
  missing any of the four fields as open. Run the oversight checks for landing pace, fix
  rounds, merged-but-not-live work and holds on the same pass.
- Read findings first and then every plan line on each pass. Check coordinator stamps with
  `tools/liveness_watchdog.py` and `docs/liveness-watchdog.md`, context in the guard
  state, and quota runway using section 7 of `skills/plangraph-oversight/references/detection.md`.
  Get these measurements from scripts. Treat a probe missed for one pass as down pending script verification.
- On the second manual dispatch, placement, liveness, handoff or relay, define an item
  to automate it. Verify the head SHA (`git rev-parse`), test receipt (run ID or log line)
  and artifact before reporting done.
  Label a result you cannot read as claimed.
- Name one review owner in the brief. It requests independent seats outside every
  writer family. Seat a blocked head only after reconciling its current review. Use
  the operating model for job evidence and promotion. Read `references/landing.md` before
  repair, promotion, rollout or close, including for attended hand-launched repair seats.
- Before opening the single fix turn, use `plangraph review publish-seat` for each completed seat
  and `plangraph review collect-fix` with the exact-head manifest. Use the collected brief once
  every required seat verifies. Rerun only the slot IDs returned on exit 1 and replace their
  receipts in the same manifest. A changed candidate head requires a new manifest.
- Send peer decisions over the signed bus and check delivery. Use fixed 30-minute
  passes and the delivery rules in `references/coordination.md`. A queued send is
  not delivered. Keep local job notices and authorised steering separate.

## Report and keep state

- Report every changed 30-minute pass in at most six lines. Give results first, then
  owner decisions with defaults, then blockers. Give exact SHAs, numbers and paths. In
  the next report explicitly name any earlier wrong claim and the corrected fact.
- Continue on accepted defaults when the owner is away. Park the item needing the
  owner's word and keep a two-minute summary. Resolve uncertain intent in order from the
  operating model, current rules, shared memory, the keeper item and its decisions, then
  the owner's words in earlier role transcripts. If answered, record the decision and continue without waiting.
- Checkpoint the attended planning session after each wave and review round. Record
  runs, artifacts, open decisions and the next step. Compact in place and resume it.
- When another session actually transfers, use the fixed forms in
  `skills/fleet-handoff/SKILL.md` and the operating model. Check the effective skill on main.
- Queue each pending skill change for the next train and tell the owner it awaits main.
  Until effective, have successors read the branch and commit named in the handoff first.

Use [test coverage](../test-coverage/SKILL.md) to select and verify affected checks.
