# Batch step providers

For a Linux writer card with `batch_steps` and no supplied epochs, the local launcher checks its sandbox, admits exactly one item and claims it under its Keeper login. A capacity queue checks ownership and extracts item keys without acquiring claims. Registration checks the roster again and confirms the holder, epoch and lease in a live snapshot. The launcher rechecks local ownership while reserving a writer place under the host admission lock. The supervisor confirms publication after the lifecycle watermark advances. The launcher replies on the same channel with a release byte before the work cutoff. A nonempty map of positive `claim_epochs` selects the existing lane guard and writer launch. An absent, null or empty map carries no claims. Invalid maps refuse registration.

A repeated batch ID replays its registration after any in-progress handoff or rollback. The replay checks the pinned supervisor before acknowledging a saved handoff or a run bound to the runner while the worktree is still being prepared. Without a batch ID, the original card and prompt identify the retry. The launcher saves a private receipt with the Keeper request key before sending it and saves the returned epochs before reading the revision snapshot. Registration allows up to 155 seconds in all and reserves 45 seconds for rollback. Rollback closes the release channel, checks ownership, fences the failed start and returns the saved epochs without waiting for the child or journal. A failed launch retains its run ID. Maintenance settles deferred journal publication. Maintenance and registration retries can retry an unconfirmed release. A replacement starts only after release is confirmed. An unreadable receipt names the run and refuses the launch.

The `claim` step verifies `chain/admission.json` and the current epochs before work on a batch whose launcher took the claim. The serving daemon renews and releases the recorded epochs through Keeper's epoch-fenced operations with an l1 or worker login. A confirmed loss retires the admission and returns any remaining live grants. An unreachable Keeper leaves the admission active. A merged or refused queue receipt releases the claim only if it names the current head. The daemon maintains successful claims for up to 48 hours from the last saved step when no matching landing receipt appears. Interrupted writers have six hours from the last saved step to resume. An expired wait raises a single alarm.

The local adapter supplies a monotonic cutoff for registration, including replays.
An absent, unreadable or expired cutoff refuses the request before checking
lanes or taking grants. The launcher checks the cutoff before sending the release
byte. An explicit supervisor checks the cutoff while waiting for the journal
and again after publishing ownership. Its journal lock timeout fences the start
even when work time remains.
A failed start returns its acquired epochs within the original registration
deadline. Maintenance defers Keeper calls during startup. To release a claim
based on a writer outcome, maintenance rereads the owner and checkpoint under
the supervisor lock. It verifies the checkpoint's saved inputs and digest and
checks landing receipts against that owner's current head.

The batch launcher samples CPU before saving an immediate start. A deferred
registration takes its first sample at activation, including after a starter
takeover. The sample runs under the drive reservation lock before choosing drives.
A CPU refusal returns the saved epochs. An admission already sampled can resume
under pressure, including before its first saved step. A run with a saved
checkpoint retains its claim and resumes at the saved step without sampling CPU
again or starting another writer.

Direct `batch-steps` calls resume a saved run with its launcher admission or
with both its verified checkpoint and bound standalone `batch-steps-claim.json`.
A standalone resume uses the saved epochs, including when interruption left
the epoch file in place before the claim step was saved. A timeout or unreachable
Keeper keeps those epochs available for retry. A fresh direct start records a
terminal refusal under that run ID. The supervisor lock protects a takeover before the first saved
step once the pinned starter exits, including after a status read closes the run,
while its launcher admission and grant remain valid. A resume with caller-supplied
batch epochs ends the matching local run with the refusal reason and leaves the
epochs with the caller.
The batch registration lock serializes takeover with rollback.
For resumed standalone runs, the first chain write uses item revisions from a
live Keeper snapshot of the saved grants.

The worktree step checks the 5 GB native writer floor before and after creation. It verifies and reuses an existing registered detached worktree, including after interruption before the worktree step was saved. It records the intended head before reserving the lane on the forge with an absence lease and the base's green receipt, and reuses that reservation when the forge still advertises both.
Reservation reads Git's porcelain report to confirm creation. Routine lane publication pushes the accepted head and receipt atomically, suppresses tag following and saves the pushed milestone for that head. For claims acquired at launch, the runner checks Keeper directly before reserving or pushing a branch, creating its pull request, and storing the merge queue handover. A refusal ends the step with Keeper's reason.

A Keeper claim collision at launch reports the held item, the claimant and the epoch, with `run not known yet` when the Keeper claim is the only evidence of the winner.
The launch receipt records each item's `updated_at` from the same live Keeper snapshot used to confirm the grant. A pending claim is settled only by an admission for the same granted epochs, even when a retry reuses a run ID.
A fresh card that names a claimant must match the serving Keeper login before acquiring epochs. A retry that names a claimant must match the saved registration, including retries that supply a run ID.

The write and fix steps save edits left by the writer through the managed staged gates, with `Plan-Item` for the admitted key and the run's `Writer` trailer. The fast-check step then checks the exact saved head. A gate whose process times out gets one retry on the same head and records `gate timed out` if it expires again.
If publishing `chain/write.json` fails after the turn saves a commit, the
step retries publication from the saved turn when the checkout still matches.
Each follow-up has its own saved turn. Recovery requires the Git configuration gate result for the completed turn before publishing its head.

Before a review, the runner requires the exact-head fast-check stamp and records the review basis.
The writer's checkout and origin must match one repository in the local host's validated registry.
A base conflict, unavailable review seat or Keeper outage stores the wait and
releases the writer place without spending a review attempt. Claim maintenance
reopens a due batch when a writer place is available. When routing requires two
families, the review waits until both seats can be filled. A move before dispatch
refreshes the same head's checks on the next pass. Once a reviewer has started, the runner collects its answer
for the exact head and the originally checked basis. The group's earliest seat
deadline applies to a completed response, whether printed or recovered.
A rejection proceeds to
fixes. An acceptance on a stale basis triggers fresh checks before another seat
is requested.
The batch runner saves one launch ticket before dispatch and resumes from it
across retries and restarts. The receipt binds the checked basis and deadline.
The attempt owns the head until all its started seats are terminal. A ticket
with no reader expires at its deadline. The runner records an expired attempt
or late completion before starting one retry. Recovery can reuse a saved
verdict from a prior ticket while run records are unavailable. Review artifacts use the reader's run ID, so
an acceptance continues to cite its own review after checks are refreshed.
A launch error ends the attempt immediately when the launcher could not start.
A head that needs a split review fails the batch with an explicit reason,
which lets claim maintenance return its epochs.
The review card includes the admitted risk tags and changed paths. When
routing calls for two independent readers, the runner sets the requirement
on the card and previews it again. It uses the same dispatch and vote rules
as a batch with an explicit pair. When two families are unavailable, the runner
saves a waiting decision and retries. Stale review bases spend the native
writer's three-attempt budget, across restarts.

After acceptance, the push step verifies the outgoing head, publishes it with
the green receipt, and finds or creates one ready pull request against main.
An independent HIGH or explicit refusal on that head blocks publication.
A completed seat without a usable answer can be followed by a new vote.
Replay finds that same ready pull request and verifies its repository, base,
branch, head and body. The body carries the writer's admitted `Plan-Item` and
`Plan-Item-Part` trailers and one `Review-Run: KEY RUN HEAD` line per voted item.

The CI step reads the exact head through the same required-check classifier as
land-queue. Pending checks and temporary read failures keep the step polling within its deadline. A failed
required check or commit status finishes the step with that observation. A green
result carries the matching workflow run and attempt or the completed
checks and commit statuses into the handover.

The final step writes one `chain/landing.json` in the writer run. It binds the
canonical repository, batch and writer run, ordered item revisions, pull
request number, reviewed head and CI evidence. The writer supervisor can end
after reading its handover back. A retry of a saved handover completes its
pending lifecycle notification without publishing another handover or contacting
the forge. The land queue owns all subsequent forge
admission and writes `chain/landing-queue.json` on the controller.
