# Batch step providers

The placed launcher checks its sandbox, admits the lane, and claims the ordered items under its authenticated Keeper principal or verifies a claimant and epoch handoff. It then counts and reserves a writer place under the host admission lock. A repeated batch ID replays its published registration. The launcher saves a private receipt with the Keeper request key before sending it and saves the returned epochs before reading the revision snapshot. Timeouts with an unknown outcome replay that key for up to ten minutes. When registration stops before publication, maintenance or a retry takes the batch lock, replays an unanswered request if needed, and returns its acquired epochs before another launch can claim. An unreadable receipt names the run and refuses the launch.

The `claim` step verifies the current epochs before work. The serving daemon uses its local `chain/admission.json` to heartbeat epochs through landing and to release them on a merged or refused landing queue receipt, a failed registration or start, or a failed or cancelled writer. It releases them after 48 hours from the last saved step when no landing record appears. Interrupted writers have six hours from their last saved step to resume. An expired wait raises a single alarm. When Keeper confirms that an item closed or its epoch is gone, the daemon releases the remaining epochs and saves the terminal reason once. A failed Keeper connection leaves the admission active for another attempt. Earlier standalone checkpoints retain their original held-claim format.

The worktree step checks the 5 GB native writer floor before and after creation. It records the intended head before reserving the lane on the forge with an absence lease and the base's green receipt. After interruption it verifies the registered detached worktree and reuses the reservation when the forge still advertises the intended head and its receipt.
Reservation reads Git's porcelain report to confirm creation. Routine lane publication pushes the accepted head and receipt atomically.

A Keeper claim collision at launch reports the held item, the claimant and the epoch, with `run not known yet` when the Keeper claim is the only evidence of the winner. Startup rollback, including recovery of an unpublished launch, returns only the epochs recorded as acquired by that launch.
The launch receipt records each item's `updated_at` from the same live Keeper snapshot used to confirm the grant. A pending claim is settled only by an admission for the same granted epochs, even when a retry reuses a run ID.
A registration retry that names a claimant must match the admitted principal, including before launch pins have been resolved.

The write and fix steps save edits left by the writer through the managed staged gates, with `Plan-Item-Part` for each admitted key and the run's `Writer` trailer. The fast-check step then checks the exact saved head. A gate whose process times out gets one retry on the same head and records `gate timed out` if it expires again.
If publishing `chain/write.json` fails after the turn saves a commit, the
step retries publication from the saved turn when the checkout still matches.

Before a review, the runner requires the exact-head fast-check stamp and records the review basis.
A move before dispatch defers review and the next invocation refreshes the
same head's checks. Once a reviewer has started, the runner collects its answer
for the exact head and the originally checked basis. A rejection proceeds to
fixes. An acceptance on a stale basis triggers fresh checks before another seat
is requested.
The batch runner saves the reader's launch ticket before dispatch and reads
only the current attempt's receipt on restart. A receipt must carry the checked
review basis. A reader on an obsolete basis keeps its seat until it finishes
or the runner observes its timeout. The runner saves an observed timeout in
the attempt receipt before recording the failed step, then retries within the
review attempt limit. Review artifacts use the reader's run ID, so
an acceptance continues to cite its own review after checks are refreshed.
A launch error ends the attempt immediately when the launcher could not start.
A head that needs a split review fails the batch with an explicit reason,
which lets claim maintenance return its epochs.

After acceptance, the push step verifies the outgoing head, publishes it with
the green receipt, and finds or creates one ready pull request against main.
It reads the number, repository, base branch, topic branch, head, and draft
status back from GitHub. The pull request body carries item trailers from the
commits and one `Review-Run: KEY RUN HEAD` line per item covered by the batch vote.
A `Plan-Item-Part` trailer keeps its part semantics.

The CI step reads the exact head through the same required-check classifier as
land-queue. Pending checks keep the step polling within its deadline. A failed
required check or commit status finishes the step with that observation. A green
result carries the matching workflow run and attempt or the completed external
checks and commit statuses into the handover.

The final step writes one `chain/landing.json` in the writer run. It binds the
canonical repository, batch and writer run, ordered item revisions, pull
request number, reviewed head and CI evidence. The writer supervisor can end
after reading its handover back. The land queue owns all subsequent forge
admission and writes `chain/landing-queue.json` on the controller.
