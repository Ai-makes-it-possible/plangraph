# Pick receipt admission fixture

The fixture in `rust/worker-core/src/run/chain_record_pick/receipt_fixture.rs`
uses the public chain reader and writer with disposable state. It pins an
ordered two-item roster with distinct preclaim and granted revisions.
Both original revisions stay in the sealed selection. Both granted revisions
appear in the expected typed Pick header so downstream readers can bind it to
the same admission and accepted vote.

## Authority needed at registration

`Sealed::open` checks integrity. A caller can reseal a changed selection.
`batch_launch_claim::start` obtains the admitted revisions from
`Services::admission_revisions`. The resulting Admission carries the
claimant, run binding, granted epochs, and granted revisions. Two distinct
preclaim revisions can produce identical candidate Pick records when paired
with that same Admission. Admission also lacks the authenticated start
approval. The claimer's identity and the starter process identity serve
different purposes from that approval.

The integration needs the authoritative start decision for the exact sealed
selection and writer run. It must carry the approved `start_given_by` and
bind the run, repository, batch, sealed digest, card digest, brief digest,
and ordered preclaim keys, epochs and revisions. The claim boundary must
establish that those preclaim pins still matched when the claim was granted
and return the matching ordered grant with its admitted revisions. The
current `Services::request_claim` sends the keys and claim request identity.
Its reply carries the granted epochs and, for a run-bound claim, the run ID.

## Integration checks

1. Use the immutable selection at the claim boundary. Change one preclaim
   revision, epoch, digest, or roster position after approval and require
   refusal. Repeat with missing approval, wrong run, batch or repository,
   and an expired selection or stale grant.
2. Pass the verified decision and grant to registration while its batch
   lock still holds. Read the result with `chain_record::read::<Pick>`.
   Verify the admitted header, the selected artifact digests, the approved
   starter, and the original sealed bytes. Fault publication after the
   atomic rename. Require replay with the same time, attempt and receipt
   bytes to clear the pending notification once. Require a conflicting
   candidate to fail without replacing the receipt.
3. In throughput `batches::project`, require the Pick to bind to the
   recorded Admission. In the landing queue handover, require the same Pick
   to bind to the accepted vote header. In each consumer, substitute a
   preclaim revision for a granted revision and require refusal of that
   proof. Repeat with the roster reversed.
4. Exercise `register_before` and `native_writer_handoff::handoff` using
   disposable state and the existing release-channel fixture. Interrupt
   after Pick publication and before `release_supervisor`. Require no
   release byte and no successful handoff acknowledgment. Then verify the
   successful path first checks the registered supervisor's durable
   ownership and cutoff, sends `START_RELEASE`, and records the
   acknowledgment. Pick durability alone establishes neither release nor
   acknowledgment.
