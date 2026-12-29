# Batch step providers

For a Linux writer card with `batch_steps` and no supplied epochs, the placed launcher checks its sandbox, admits exactly one item and claims it under its Keeper login. A capacity queue checks ownership and extracts item keys without acquiring claims. Registration checks the roster again and confirms the holder, epoch and lease in a live snapshot. The launcher rechecks local ownership while reserving a writer place under the host admission lock. The supervisor confirms publication after the lifecycle watermark advances. The launcher replies on the same channel with a release byte before the work cutoff. A nonempty map of positive `claim_epochs` selects the existing lane guard and writer launch. An absent, null or empty map carries no claims. Invalid maps refuse registration.

A repeated batch ID replays its registration after any in-progress handoff or rollback. The replay reports a saved handoff or a run already bound to the runner while the worktree is still being prepared. Without a batch ID, the original card and prompt identify the retry. The launcher saves a private receipt with the Keeper request key before sending it and saves the returned epochs before reading the revision snapshot. Registration allows up to 155 seconds in all and reserves 45 seconds for rollback. Rollback closes the release channel, checks ownership, fences the failed start and returns the saved epochs without waiting for the child or journal. A failed launch retains its run ID. Maintenance or a retry settles deferred publication and retries any unconfirmed release. A replacement starts only after release is confirmed. An unreadable receipt names the run and refuses the launch.

The `claim` step verifies `chain/admission.json` and the current epochs before work on a batch whose launcher took the claim. The serving daemon renews and releases the recorded epochs. The saved admission records whether Keeper bound its grants to the acquiring run. These grants carry that run ID on every lease write, including after a daemon restart. Worker and l1 logins use the configured `pg` client to claim, renew and return fresh grants. A confirmed loss retires the admission and returns any remaining live grants. An unreachable Keeper leaves the admission active. The daemon maintains these successful claims through landing for up to 48 hours without a landing receipt. Interrupted writers have six hours from the last saved step to resume. An expired wait raises a single alarm.
A run-bound grant must echo the requested run and include a positive epoch. A renewal must echo the saved run and epoch. If a grant fails validation, registration returns its acknowledged epochs using the acquiring run.
A refused renewal keeps the admission when live Keeper shows the saved run and epoch in review. A failed return requires live Keeper evidence that the saved claim has ended.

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

Standalone runs under ordinary logins keep the original held-claim checkpoint format and verify every granted epoch with Keeper before saving it, including when the request key replays an earlier response. If a standalone checkpoint write fails, the runner returns its new grants before reporting the failure. A spawner login needs a fresh start through the spawner when there is no saved admission. A direct resume can take over a valid launcher admission before its first saved step once the pinned starter exits, including after a status read reconciles the run. The supervisor lock protects that decision and the batch registration lock serializes takeover with rollback. A resume with caller-supplied batch epochs is refused and preserves the caller's grants.

The CI classifier receives one JSON object on stdin with `repo`, `head` and `pr`. It must echo that tuple and supply `classification` (`green` or `red`), `run` and `attempt` for the authoritative completed test attempt. The command has a 30-minute bound.

The train provider receives `repo`, `batch_key`, `head`, `pr`, `run` and `attempt` from the saved green CI row. It must reconcile by that tuple and return it with `train` and `manifest` only after verifying inclusion. The caller supplies a stable `PG_IDEMPOTENCY_KEY` across attempts and bounds each call to two minutes. A red row ends the batch before train admission.

Use audited, absolute provider executables pinned by the admitted card. The command consumes their receipts. Provider deployment and feeder rollout are separate work.
Trial selection uses the runner's hosted owner/repository and GitHub override checks.

The worktree step checks the 5 GB native writer floor before and after creation. It verifies and reuses an existing registered detached worktree, including after interruption before the worktree step was saved. It records the intended head before reserving the lane on the forge with an absence lease and the base's green receipt, and reuses that reservation when the forge still advertises both.
Reservation reads Git's porcelain report to confirm creation. Routine lane publication pushes the accepted head and receipt atomically. For claims acquired at launch, the runner checks Keeper directly before reserving or pushing a branch, creating its pull request, and handing off to the train provider. A refusal ends the step with Keeper's reason.

A Keeper claim collision at launch reports the held item, the claimant and the epoch, with `run not known yet` when the Keeper claim is the only evidence of the winner.
The launch receipt records each item's `updated_at` from the live Keeper snapshot used to confirm the grant. Before saving a run-bound admission, the launcher also verifies the item's live run binding against the acquiring run. A pending claim is settled only by an admission for the same granted epochs, even when a retry reuses a run ID.

The write and fix steps use the managed staged gates and save outstanding edits with one `Plan-Item:` trailer for the admitted item. A clean older multi-item checkpoint can finish. A multi-item checkpoint with pending edits keeps those edits in the tree and reports a refusal. The managed hook and head gate use the main branch's trailer rules until the trailer-reader change lands separately. The fast-check step checks the exact saved head. A gate whose process times out gets one retry on the same head and records `gate timed out` if it expires again.

Before a review, the runner requires the exact-head fast-check stamp and records the review basis. When the reviewer reports `base_stale` (the basis moved after the saved checks), the runner re-runs fast checks to publish a new stamp and basis, saves the stale report as `review_base_retry`, and retries. The first review plus its retries never exceed `REVIEW_TRIES` (three) reviews in total; a third stale report fails the step.

## Batch review vote

Install compact vote readers on every controller before setting `publish_review_vote = true` in a launcher-admitted Linux writer card's `batch_steps` object. Publication is off by default and the runner uses the existing review path.

The supervisor derives `chain/vote.json` from a digest-bound review checkpoint after the runner publishes its last row. Terminal recovery can use the last digest-bound row with an unmatched intent and leaves that intent untouched. It verifies the launch request digest before using the card opt-in. The 4 KiB payload carries the review state, checked head and basis, family totals, and roster digest. A waiting vote names a live seat on the exact head and hashes its evidence. A pending group replacement can also wait during the gap between seats. Evaluated results, including bound NOREVIEW refusals, carry the review run ID and result digest together.

The supervisor resolves Git metadata and stages and syncs the vote before taking the lifecycle journal lock. Inside the lock, it checks the run record, confirms the local origin/main ref for acceptance or the live group and seat for a wait, and replaces the vote with one rename before the deadline. It then notifies the journal separately. A failure records a `vote_write_warning`. The next pass can repair the copy or its notification while the batch continues with its saved review result. Part A2 readers check freshness when consuming the vote.

The recovery scan revisits ended and cancelled writers to publish the terminal refusal from saved evidence. It reuses available family totals and avoids Git and Python on that path. Part A2 readers give the terminal run record precedence, including when vote publication fails.
