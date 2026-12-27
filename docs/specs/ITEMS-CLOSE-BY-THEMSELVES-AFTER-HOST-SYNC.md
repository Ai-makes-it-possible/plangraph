# ITEMS-CLOSE-BY-THEMSELVES-AFTER-HOST-SYNC

## Goal

An item progresses from merged to installed to watched to closed. Keeper
requires a proof for every point in the current done criteria and retains the
accepted review. Points, checks and current evidence stay visible while an item
waits. Items without a runtime installation can close after a green merge once
their named tests are proven.

## Acceptance plans and landing

Declare checked points in [acceptance.d](../../acceptance.d/README.md). The file
name is the item ID and the file contains the qualified Keeper key. The merge
record supplies the exact reviewed head, merge commit, merge time and run, also
for a squash. Before the landing producer is deployed, the existing merge-close
path supplies the merge commit. Check a test's identity against the source on
main and require a passing result from the merge run or a later main run
containing that merge. The standing merge, CI and review points use their
respective verified evidence.

## Installation and watch

Use the verified release receipt on each computer in the item's deployment
scope. Each activated revision must contain the merge. Use the same local
activation identity on healthy no-op ticks and a new identity on a new install,
adoption or rollback. Bind the live answer to computer, activation, revision,
item, point, exact acceptance file digest and UTC observation time. A current
receipt and a pass from the active revision both matter.

Host-sync runs checks after activation and on ordinary ticks when checks are
due. The watch starts once all initial checks pass for the newest installation.
Checks pass again after two hours, or 24 hours if any landing of the item touched
the spawner, feeder, Keeper or landing program. The watch must be free of
incidents for the item. A failed check leaves the item
open and raises one incident per batch and failed step. Unclear results can be
retried. The recorded watch end is the time of the final end-of-watch pass.

## Executor and records

Reuse the shared live probe executor, with a 60-second budget per host tick and
at most 64 KiB of captured stdout. Resolve literal argv against the verified
installed binaries. Compare whole output and preserve its final newline. Treat
a completed nonzero exit or valid output mismatch as failed. Treat a timeout,
unreadable or oversized output or a failed spawn as unclear. Redact arguments
and expected output before execution. Refuse a template that needs redaction.
Publish the verdict and time without raw stdout, stderr or credentials.

Store the protected records in `chain/` under the writer run. On each installer
host-sync writes `install.json`, including the computer, activation, revision, landing binding,
acceptance digest, answers and watch times. Keeper writes `outcome.json` with the
item state, missing goals and their available proof references. The controller
accepts another computer's watch only from its authenticated lifecycle page and
keeps its copy in `install.<computer>.json`. The daemon carries the controller's
landing to installers through the same pages. Controller-owned files retain their ownership
during a refresh. Record writes are atomic and changing content advances the
attempt number.

## Keeper close

Prepare receipts, source and CI observations before taking the write lock. Read
the item and compare its current receipts again at the write. If either changes,
defer to the next pass. The proof decision supplements the deployment rule and
the accepted review. The same decision serves the decision, review, named
merge and scheduled merge writes. A declared owner decision can satisfy a
decision item. Research requires the program to verify the named artifact.
Show missing points through Keeper and the merge-close report and state.

An expiring one-day shadow records what the proof decision would refuse.
Items with an acceptance file use the gate throughout the shadow. If a watch
fails before close, keep the item open. Reopening a previously closed item and
the coordinator's audit of 30 closes belong to the follow-up batch.
