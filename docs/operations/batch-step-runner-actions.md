# Batch step providers

The placed launcher checks its sandbox, admits the lane, and claims the ordered items under its authenticated Keeper principal or verifies a claimant and epoch handoff. It then counts and reserves a writer place under the host admission lock. A repeated batch ID replays its published registration. The launcher saves a private receipt with the Keeper request key before sending it and saves the returned epochs before reading the revision snapshot. Timeouts with an unknown outcome replay that key for up to ten minutes. When registration stops before publication, maintenance or a retry takes the batch lock, replays an unanswered request if needed, and returns its acquired epochs before another launch can claim. An unreadable receipt names the run and refuses the launch.

The `claim` step verifies `chain/admission.json` and the current epochs before work. For acquired claims, the serving daemon releases them on a merged or refused landing queue receipt, a failed registration or start, or a failed or cancelled writer. It renews claims for successful work through landing, and releases them after 48 hours from the last saved step when no landing record appears. Interrupted writers have six hours from their last saved step to resume. An expired wait raises a single alarm. When Keeper confirms that an item closed or its epoch is gone, the daemon releases the remaining epochs and saves the terminal reason once. A failed Keeper connection leaves the admission active for another attempt. Handed-over epochs are only verified, never renewed or released by the launcher or watcher. Earlier standalone checkpoints retain their original held-claim format.

The worktree step checks the 5 GB native writer floor before and after creation. It records the intended head before reserving the lane on the forge with an absence lease and the base's green receipt. After interruption it verifies the registered detached worktree and reuses the reservation when the forge still advertises the intended head and its receipt.
Reservation reads Git's porcelain report to confirm creation. Routine lane publication pushes the accepted head and receipt atomically.

A Keeper claim collision at launch reports the held item, the claimant and the epoch, with `run not known yet` when the Keeper claim is the only evidence of the winner. Startup rollback, including recovery of an unpublished launch, returns only the epochs recorded as acquired by that launch.
The launch receipt records each item's `updated_at` from the same live Keeper snapshot used to confirm the grant. A pending claim is settled only by an admission for the same granted epochs, even when a retry reuses a run ID.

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

After acceptance, the push step verifies the outgoing head, publishes it with
the green receipt, and finds or creates one ready pull request against main.
It reads the number, repository, base branch, topic branch, head, and draft
status back from GitHub. The pull request body carries item trailers from the
commits and one `Review-Run: KEY RUN HEAD` line per item covered by the batch vote.
A `Plan-Item-Part` trailer keeps its part semantics.

The CI step reads the exact head through the same required-check classifier as
land-queue. A pending check keeps the step polling within its deadline. A green
result carries the pull request workflow run and attempt into the handover.

The final step writes one `chain/landing.json` in the writer run. It binds the
canonical repository, batch and writer run, ordered item revisions, pull
request number, reviewed head and CI attempt. The writer supervisor can end
after reading its handover back. The land queue owns all subsequent forge
admission and writes `chain/landing-queue.json` on the controller.
