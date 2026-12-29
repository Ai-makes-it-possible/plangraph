# Batch step providers

For a Linux writer card with `batch_steps` and no supplied epochs, the placed launcher checks its sandbox, admits exactly one item and claims it under its Keeper login. A capacity queue checks ownership and extracts item keys without acquiring claims. Registration checks the roster again and confirms the holder, epoch and lease in a live snapshot. The launcher rechecks local ownership while reserving a writer place under the host admission lock. The supervisor confirms publication after the lifecycle watermark advances. The launcher replies on the same channel with a release byte before the work cutoff. A nonempty map of positive `claim_epochs` selects the existing lane guard and writer launch. An absent, null or empty map carries no claims. Invalid maps refuse registration.

A repeated batch ID replays its registration after any in-progress handoff or rollback. The replay reports a saved handoff or a run already bound to the runner while the worktree is still being prepared. Without a batch ID, the original card and prompt identify the retry. The launcher saves a private receipt with the Keeper request key before sending it and saves the returned epochs before reading the revision snapshot. Registration allows up to 155 seconds in all and reserves 45 seconds for rollback. Rollback closes the release channel, checks ownership, fences the failed start and returns the saved epochs without waiting for the child or journal. A failed launch retains its run ID. Maintenance or a retry settles deferred publication and retries any unconfirmed release. A replacement starts only after release is confirmed. An unreadable receipt names the run and refuses the launch.

The `claim` step verifies `chain/admission.json` and the current epochs before work on a batch whose launcher took the claim. The serving daemon renews and releases the recorded epochs through Keeper's epoch-fenced operations with an l1 or worker login. A confirmed loss retires the admission and returns any remaining live grants. An unreachable Keeper leaves the admission active. The daemon maintains these successful claims through landing for up to 48 hours without a landing receipt. Interrupted writers have six hours from the last saved step to resume. An expired wait raises a single alarm.

The local adapter supplies a monotonic cutoff for registration, including replays.
The batch launcher samples CPU before saving an immediate start. A deferred
registration takes its first sample at activation, including after a starter
takeover. The sample runs under the drive reservation lock before choosing drives.
A CPU refusal returns the saved epochs. An admission already sampled can resume
under pressure, including before its first saved step.
An explicit supervisor checks the cutoff while waiting for the journal and after
publishing ownership. Expiry fences the start and returns its saved grants.
An absent, unreadable or expired cutoff refuses the request before checking lanes or taking grants.

Direct `batch-steps` calls refuse a launch registration whose starter still owns the run.

Standalone runs keep the original held-claim checkpoint format and verify every granted epoch with Keeper before saving it, including when the request key replays an earlier response. If a standalone checkpoint write fails, the runner returns its new grants before reporting the failure. A direct resume can take over a valid launcher admission before its first saved step once the pinned starter exits, including after a status read reconciles the run. The supervisor lock protects that decision and the batch registration lock serializes takeover with rollback. A resume with caller-supplied batch epochs is refused and preserves the caller's grants.

The CI classifier receives one JSON object on stdin with `repo`, `head` and `pr`. It must echo that tuple and supply `classification` (`green` or `red`), `run` and `attempt` for the authoritative completed test attempt. The command has a 30-minute bound.

The train provider receives `repo`, `batch_key`, `head`, `pr`, `run` and `attempt` from the saved green CI row. It must reconcile by that tuple and return it with `train` and `manifest` only after verifying inclusion. The caller supplies a stable `PG_IDEMPOTENCY_KEY` across attempts and bounds each call to two minutes. A red row ends the batch before train admission.

Use audited, absolute provider executables pinned by the admitted card. The command consumes their receipts. Provider deployment and feeder rollout are separate work.

The worktree step checks the 5 GB native writer floor before and after creation. It verifies and reuses an existing registered detached worktree, including after interruption before the worktree step was saved. It records the intended head before reserving the lane on the forge with an absence lease and the base's green receipt, and reuses that reservation when the forge still advertises both.
Reservation reads Git's porcelain report to confirm creation. Routine lane publication pushes the accepted head and receipt atomically. For claims acquired at launch, the runner checks Keeper directly before reserving or pushing a branch, creating its pull request, and handing off to the train provider. A refusal ends the step with Keeper's reason.

A Keeper claim collision at launch reports the held item, the claimant and the epoch, with `run not known yet` when the Keeper claim is the only evidence of the winner.
The launch receipt records each item's `updated_at` from the same live Keeper snapshot used to confirm the grant. A pending claim is settled only by an admission for the same granted epochs, even when a retry reuses a run ID.

The write and fix steps use the managed staged gates and save outstanding edits with one `Plan-Item:` trailer for the admitted item. A clean older multi-item checkpoint can finish. A multi-item checkpoint with pending edits keeps those edits in the tree and reports a refusal. The managed hook and head gate use the main branch's trailer rules until the trailer-reader change lands separately. The fast-check step checks the exact saved head. A gate whose process times out gets one retry on the same head and records `gate timed out` if it expires again.

Before a review, the runner requires the exact-head fast-check stamp and records the review basis. It revalidates that basis against `origin/main` before replaying a saved vote. When the basis moves after the saved checks, the runner re-runs fast checks to publish a new stamp and basis, saves the stale report as `review_base_retry`, and retries. The third stale report fails the step. Replaying a recorded reader receipt adds no round or history entry.

The native batch single-reader step gives an unusable answer one more reading of the same head. It includes the diagnosis and output rules, including when the reader finished without a verdict. A card's pinned leg stays pinned. The private `vote.json` keeps the answers and their diagnoses. Two unusable answers fail the step with both reasons. An actionable change request goes to the writer's existing fix step.

The step saves the launch card identity before dispatch on the writer's machine and gives the spawner its 180-second admission window plus a margin. A confirmed failure leaves its cause in `waiting.reason`. When the route has no available seat, the step retries with increasing pauses within the one-hour limit. A lost acknowledgement is reconciled from the local run store.

If a forwarded launch or an expired wait leaves a reader unresolved, the batch stops with `batch_reader_launch_unresolved`. Admission holds later writers while the previous reader can still own a process. A settled review failure can release admission when it left no verdict file.

The batch reader can find uncollected symbols and callers in the checkout. Its prompt includes up to forty quoted, redacted lines from the exact-head fast-check log.
