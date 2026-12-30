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

See the [Pick receipt integration checks](pick-receipt-checks.md) for
publication, exact replay, downstream binding, and supervisor release.
