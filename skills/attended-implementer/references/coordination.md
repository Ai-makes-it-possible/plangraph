# Coordinators and messages

Read when you start or replace a coordinator, or exchange messages with one.

## Contents

- Starting and replacing a coordinator
- Peer decisions
- Delivery
- Waiting

## Starting and replacing a coordinator

1. Start only what the owner allowed. For a chain owner follow [phase-batch orchestration](../../phase-batch-orchestration/SKILL.md#chain-and-session); use the general coordinator procedure below for other roles. Launch those roles through the spawner (`plangraph_session_launch`,
   `plangraph_session_relaunch`); no hand-rolled launcher.
2. Read the original's launch spec first and copy its model, effort, host and options exactly.
   Check the new session's reported settings against it before you mark it ready
   (`plangraph_session_mark_ready`); a mismatch is stopped and relaunched, not accepted.
3. Give it a brief: goal, batch and item keys, write set, done check, the standing rules of
   `SKILL.md`, and an output format of at most 10 lines.
4. Stop a coordinator that is done or idle with no pending work; a stopped session holds no
   claims (release them first). Replace one that is down per the liveness script, not on a guess.

## Peer decisions

- Send peer decisions over the signed fleet bus. Keep local job notices and authorised
  steering on their own paths.
- Fixed 30-minute passes. Read delivered decisions and notices together, act, and send
  one answer of at most 40 lines. Between passes use one-line `DONE`, `BLOCKED` or
  `GO-REQ` notices. Send an immediate decision only when production is breaking or
  work is being destroyed. State which in its first line.

## Delivery

- Require the recipient's acknowledgement or reply. A local file, private message or
  transport send alone proves no peer acceptance. After one pass without acknowledgement,
  reconcile delivery, retry the same message once and check the peer's liveness stamp.
- Resolve the peer's live session name right before every direct send; sessions hand off and an
  old counter name fails.
- A coordinator of another vendor's agent reads queued messages only after its turn ends; send
  through its steer channel so a running turn takes the message.

## Waiting

Wait with one background command that exits or a task notification; never poll or sleep.
For a session digest use the installed wrapper or `plangraph resume-digest --role ROLE`.
Use `plangraph resume-digest JOB` to recover job waits. A session's missing completion
still requires the executing attempt and result to be checked.
Verify parent-session delivery and check your own inbox. Reconcile failed or refused runs
over the last 24 hours against run records and start safe recovery in that pass. The shared
`inbox/parent.jsonl` has no reader. Never rely on it for completion.
