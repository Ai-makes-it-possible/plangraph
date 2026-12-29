# Batch receipts on Now

## Publication on Now

Set `PLANGRAPH_WEB_BATCHES_OWNER_ONLY=on` only with the owner restriction in the [profile hand-over](WEB-LOGIN-AND-USER-PROFILES.md). The publisher leaves batch publication off by default and reports an unrecognized setting. Turning it off or losing the private-word list withdraws `batches.json` from the served and kept releases before the next release is built. Now omits the batch section when the file is absent or access is refused.

The schema 1 file records UTC epoch seconds. One row per batch ID shows the newest writer attempt with retained evidence in the last 48 hours. An unresolved wait or break stays visible past that window while its records are retained. Item revisions describe the evidence and may change between stages. Broken and waiting batches appear first. The 300,000-byte limit keeps the leading rows that fit and reports the rest in `omitted`.

Now shows eight stages in order. Pick, place and claim, write and check, review, land, install and watch, close, and shown. It marks the first broken stage, including install or close. Missing stages say whether the receipt has yet to be written, is unreadable, or belongs to another owner. Waiting stages show the recorded reason and any recorded seat retries. The page says when the publication policy withholds a reason. Shown uses the publication time. Close follows the Keeper outcome receipt. The page sends no first-break incidents to pipeline-plan because those incidents could expose hidden projects.

The publisher applies the release's private-word mask to computer names, reasons and proof text. It uses visible plan item keys. If the redactor masks an opaque batch ID, the projection uses `batch-` followed by its lowercase SHA-256 as the public ID. Proof links are limited to the batch data file, visible plan items, and pull requests, runs or commits in the configured repository.

## Producer records

The shared `pg_worker_core::run::chain_record` module is the wire contract. Each file lives under `runs/<writer_run_id>/chain/` in the spawner state directory. The reader rejects linked run directories, chain directories and receipt files. The first attempt is 1 and a replacement increments it by one. An identical replay leaves the receipt untouched. A common header carries `schema`, `attempt`, `batch_id`, `writer_run_id`, `repository`, ordered `items` with `key` and string `revision`, RFC 3339 `time`, and `state`. Pending and unsuccessful receipts require `reason`. A write is running when saved and done when checked.

| File | Producer | What the page reads |
| --- | --- | --- |
| `pick.json` | H1 feeder and launch adapter | Pick identity, selection reason and time |
| `admission.json` | B1 launcher and b1b claim | Writer computer, admission and claim state |
| `write.json` | B4 batch runner | Exact head, gate state and check stamp |
| `vote.json` | B3 review | Reviewed head, seats and recorded wait |
| `landing.json` | B4 writer | Pull request handover and reviewed head |
| `landing-queue.json` | B4 controller queue | Queue, refusal or merge receipt for the pull request |
| `install.json` | B6 host-sync | Activation readbacks, watch interval, goal answers and optional incident item key |
| `outcome.json` | B6 Keeper gate | Close state, goal proof lines and references, and optional incident item key |

A valid queue receipt takes precedence over the matching handover. Review and landing must match the current write head. Install and close use the same batch and writer-run identity and require a matching merge when write evidence exists. Receipt attempts select the current evidence for each stage. Receipt clocks supply display times and age, without deciding which proofs belong together. An accepted vote needs supporting seats with zero HIGH findings and coverage ending at the reviewed head. A queue receipt in state `waiting` can carry the reason a merge time is pending. A queue receipt in state `merged` requires a merge time, merge commit and merge run. Now shows the check stamp, seat verdicts, activation readback and goal answers with each stage's links. A close with missing goals has no completed proof.

An admission receipt in state `released` shows as done when its reason is `landing merged`. Other valid releases show as broken. A release without a reason fails receipt validation and the page shows the step as missing.

## Remote ownership

A local writer receipt is bound to a run record for the controller's own computer, including `local` and registry aliases. Now reports unreadable local run records and names unmatched computers under the private-word policy. For a remote writer, the authenticated owner in `run-lifecycle/owner-projection.json` must match the `fetched_from` host that the daemon recorded when it imported the receipt. Now reports an unavailable, unsuccessful or stale owner poll alongside retained evidence. A remote batch without a readable receipt needs a daemon change to supply its authenticated batch ID, repository and roster. The controller reads its own `landing-queue.json` and `outcome.json` directly from the run directory.

Admission is the only producer wired in this part. The other stage producers and the nightly reader remain open. Live proof of a completed batch and a stored wait remains open until those producers and the transport are available.
