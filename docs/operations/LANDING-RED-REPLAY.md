# Landing red receipt replay

`rust/worker-core/tests/landing_red_replay.rs` uses separate temporary state roots for the
controller and the writer. It writes receipts with `chain_record::write` and reopens the
journal with `lifecycle::page` from a saved cursor. Lifecycle pages carry the current
owner-scoped receipts. Earlier journal cursors therefore expose the latest files for
that owner when read again.

After the controller records `merge-run-red`, the consumer sees a refused queue receipt
with its pull number, original reviewed head and failed run ID. Replaying the exact
receipt leaves the cursor unchanged. A changed callback needs the next receipt attempt.
Batch, repository and ordered item roster conflicts fail even with that next attempt.

A new checked write is visible while the previous vote and handover still name the old
head. The fixture then supplies a fresh other-family seat and matching handover for the
repaired head. The controller imports the writer page through `chain_record::import`.
Reopening the controller state exposes both heads in their respective typed receipts.
The controller page still publishes the original refusal. The fixture covers receipt
persistence and publication. Queue decisions, job dispatch and verification of the
reviewer's serving evidence belong to the controller and writer entry points.

The replay fixture writes its votes in the legacy full form (no compact summary). The controller
reads both forms, so the replay does not depend on which form a sender uses.
