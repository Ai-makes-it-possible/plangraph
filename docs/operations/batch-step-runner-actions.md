# Batch step providers

For a placed launch, the launcher claims the ordered items under its authenticated Keeper principal or verifies a claimant and epoch handoff. Timeouts replay the same request key for up to ten minutes. A repeated batch ID on the chosen computer returns the existing run. The `claim` step verifies `chain/admission.json` and the current epochs before work. The serving daemon renews the admitted epochs while a writer, review or pull request is active. It releases the epochs on a merged or refused landing record or an ended run without a head. The daemon uses the same Keeper principal and stores only the claimant name in the admission. Earlier standalone checkpoints retain their original claim format.

The CI classifier receives one JSON object on stdin with `repo`, `head` and `pr`. It must echo that tuple and supply `classification` (`green` or `red`), `run` and `attempt` for the authoritative completed test attempt. The command has a 30-minute bound.

The train provider receives `repo`, `batch_key`, `head`, `pr`, `run` and `attempt` from the saved green CI row. It must reconcile by that tuple and return it with `train` and `manifest` only after verifying inclusion. The caller supplies a stable `PG_IDEMPOTENCY_KEY` across attempts and bounds each call to two minutes. A red row ends the batch before train admission.

Use audited, absolute provider executables pinned by the admitted card. The command consumes their receipts. Provider deployment and feeder rollout are separate work.

The worktree step checks the 5 GB native writer floor before and after creation. It reserves the lane at the admitted base on the forge with an absence lease and the base's green receipt. Only a fresh branch creation or the branch head in this run's saved admission permits the writer to start.
Reservation reads Git's porcelain report to confirm creation. Routine lane publication pushes the accepted head and receipt atomically.

A Keeper claim collision at launch reports the held item, the claimant and the epoch, with `run not known yet` when the Keeper claim is the only evidence of the winner.
The launch receipt records each item's `updated_at` from the same live Keeper snapshot used to confirm the grant.

The write and fix steps save edits left by the writer through the managed staged gates, with `Plan-Item-Part` for each admitted key and the run's `Writer` trailer. The fast-check step then checks the exact saved head. A gate whose process times out gets one retry on the same head and records `gate timed out` if it expires again.

Before a review, the runner requires the exact-head fast-check stamp and records the review basis. When the reviewer reports `base_stale` (the basis moved after the saved checks), the runner re-runs fast checks to publish a new stamp and basis, saves the stale report as `review_base_retry`, and retries. The first review plus its retries never exceed `REVIEW_TRIES` (three) reviews in total; a third stale report fails the step.
