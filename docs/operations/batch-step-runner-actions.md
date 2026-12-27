# Batch step providers

The placed launcher checks its sandbox, admits the lane, and claims the ordered items under its authenticated Keeper principal or verifies a claimant and epoch handoff. It then counts and reserves a writer place under the host admission lock. A repeated batch ID replays its published registration. Each claim attempt is numbered on disk before the request. Timeouts with an unknown outcome replay that key for up to ten minutes. A confirmed refusal or release lets the next launch use a fresh key, and an unreadable admission names the run and refuses the launch.

The `claim` step verifies `chain/admission.json` and the current epochs before work. The serving daemon releases claims on a merged or refused landing queue receipt, a failed registration or start, or a failed or cancelled writer. It renews claims for successful work through landing, and releases them after 48 hours from the last saved step when no landing record appears. Interrupted writers have six hours from their last saved step to resume. An expired wait raises a single alarm, and the daemon saves the release reason using the same Keeper principal. Earlier standalone checkpoints retain their original held-claim format.

The CI classifier receives one JSON object on stdin with `repo`, `head` and `pr`. It must echo that tuple and supply `classification` (`green` or `red`), `run` and `attempt` for the authoritative completed test attempt. The command has a 30-minute bound.

The train provider receives `repo`, `batch_key`, `head`, `pr`, `run` and `attempt` from the saved green CI row. It must reconcile by that tuple and return it with `train` and `manifest` only after verifying inclusion. The caller supplies a stable `PG_IDEMPOTENCY_KEY` across attempts and bounds each call to two minutes. A red row ends the batch before train admission.

Use audited, absolute provider executables pinned by the admitted card. The command consumes their receipts. Provider deployment and feeder rollout are separate work.

The worktree step checks the 5 GB native writer floor before and after creation. It records the intended head before reserving the lane on the forge with an absence lease and the base's green receipt. After interruption it verifies the registered detached worktree and reuses the reservation when the forge still advertises the intended head and its receipt.
Reservation reads Git's porcelain report to confirm creation. Routine lane publication pushes the accepted head and receipt atomically.

A Keeper claim collision at launch reports the held item, the claimant and the epoch, with `run not known yet` when the Keeper claim is the only evidence of the winner. Startup rollback, including recovery of an unpublished launch, returns only the epochs recorded as acquired by that launch.
The launch receipt records each item's `updated_at` from the same live Keeper snapshot used to confirm the grant.

The write and fix steps save edits left by the writer through the managed staged gates, with `Plan-Item-Part` for each admitted key and the run's `Writer` trailer. The fast-check step then checks the exact saved head. A gate whose process times out gets one retry on the same head and records `gate timed out` if it expires again.
If publishing `chain/write.json` fails after the turn saves a commit, the
step retries publication from the saved turn when the checkout still matches.

Before a review, the runner requires the exact-head fast-check stamp and records the review basis.
A move before dispatch defers review and the next invocation refreshes the
same head's checks. Once a reviewer has started, the runner collects its answer
for the exact head and the originally checked basis. A rejection proceeds to
fixes. An acceptance on a stale basis triggers fresh checks before another seat
is requested.
For a head above the split limit, the existing review path re-runs fast checks
and records the stale report as `review_base_retry`. That path allows
`REVIEW_TRIES` (three) reviews in total, with a third stale report failing the step.
