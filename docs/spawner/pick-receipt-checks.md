# Pick receipt integration checks

Use the [admission fixture](PICK-RECEIPT-A2.md) for the ordered preclaim
and granted revisions. Run these checks when wiring the verified approval
and grant into registration.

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
