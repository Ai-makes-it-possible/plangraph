# Batch receipts on Now

## The page and nightly input

The live-page release publishes the owner-only `batches.json` beside `agents.json`. Now hides the batch section when the server refuses access. Now and the nightly reader can use this same schema 1 file. Its `generated_at` and all stage times are UTC epoch seconds. The file carries one row per batch, attributed to the writer computer. It puts broken and waiting batches first and includes batches with retained evidence in the 48 hours ending at publication. The 300,000-byte publication limit keeps the leading rows that fit and reports the rest in `omitted`.

Each row has eight stages in order. Pick, place and claim, write and check, review, land, install and watch, close, and shown. Each stage has a state, a timestamp when a receipt supplies one, and a proof link when available. Waiting shows the producer's reason. Missing means the matching receipt is absent or unreadable. Shown uses the publication time. Close follows only the Keeper outcome receipt.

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

A valid queue receipt takes precedence over the matching handover. While the newest write has no head, its review and landing are shown as missing. A completed write needs a check stamp, an accepted vote needs its seats, and an installed batch needs an activation. A close with missing goals has no completed proof. Retained legacy landing and completion histories continue to supply throughput separately.

An admission receipt in state `released` shows as done when its reason is `landing merged`. Other valid releases show as broken. A release without a reason fails receipt validation and the page shows the step as missing.

## Remote ownership and incident delivery

A local writer receipt is bound to a run record for the controller's own computer, including `local` and registry aliases. Now counts retained runs in the repository whose computer cannot be matched and names their computers under the private-word policy. For a remote writer, the authenticated owner in `run-lifecycle/owner-projection.json` must match the `fetched_from` host that the daemon recorded when it imported the receipt. If the snapshot is missing or unreadable, Now names the file and the reason alongside the available local rows. The controller reads its own `landing-queue.json` and `outcome.json` directly from the run directory.

On publication, the first broken stage among Pick through Land requests a Keeper incident for pipeline-plan. The publisher resolves the stage owner from a unique original `plangraph:ONE-PIPELINE-<lane>-` item in the plan. Lane H1 owns Pick, B1 owns Place and claim, B4 owns Write and check and Land, and B3 owns Review. A completed owner can receive a linked Keeper regression. The existing live-page alert ledger remembers delivery by batch. Install and watch and Close display the incident recorded by B6.

The publisher loads the private-word list before delivering pipeline incidents. A masked batch ID uses the same stable alias in the incident, the alert ledger and `batches.json`. The publisher withholds private owner keys and evidence links. An unreadable list holds back both pipeline incidents and batch rows.

The coordinator verifies the live result after the producers and transport land. Use one batch with all eight stages and proof, and another batch with a stored wait reason. The release makes the same input available to the nightly reader without scheduling another collection.
