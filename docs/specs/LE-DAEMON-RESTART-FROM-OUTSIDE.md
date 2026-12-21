# LE-DAEMON-RESTART-FROM-OUTSIDE

- plan_source. Supplied keeper digest for `plangraph:LE-DAEMON-RESTART-FROM-OUTSIDE`.
- base commit. `38e38aaee`.
- card SHA-256. 210854cd54b865407da7d909a2f18bae80e739ab3b24ea3e99d14f0d5010f047
- tree SHA-256. f1cc9b559895dc36cf0ede44f74d661ad8a5abf3d65a5c77999482cda6e03339
- evidence_after_deploy. On an approved planned restart, retain the outside executor record, daemon invocation IDs before and after, and recovery readback for the affected background sessions.

## Objective

Run Claude daemon maintenance from an outside executor and surface confirmed restart losses in resume-digest.

## Decision sources

D-5860, D-6143 and D-6763 establish outside-executor maintenance. Main’s lifecycle unit runs boot-resume at `deploy/systemd/pg-fleet-lifecycle.service:10` and pre-shutdown at `deploy/systemd/pg-fleet-lifecycle.service:11`. The current pair output has only handoff, card and time (`rust/pg-spawnd/src/session/restart/shutdown.rs:120`). The current boot-resume guard keys on kernel boot ID (`rust/pg-spawnd/src/session/restart/cli.rs:196`, `rust/pg-spawnd/src/session/restart/shutdown.rs:167`). Use a daemon-invocation receipt for restart attribution. Leave kernel boot recovery governed by its existing guard.

## State and ownership

Persist a versioned restart receipt below the lifecycle state root, keyed by the outgoing daemon service invocation. Pre-shutdown records schema version, UTC observation time, systemd InvocationID for the daemon, and exact live local background session IDs and role names; keep the handoff pair records for their existing purpose. An incomplete roster is marked unknown. The existing boot-resume entry reads the incoming daemon InvocationID and writes a post observation only when it differs from the outgoing invocation. Record observation time, exact post-roster identities and observed recovery disposition, including skipped, manual resume and replacement where proved. Re-read after documented manual resume during the same invocation. An absent old background session plus verified invocation change is restart loss, even if another session serves the same role. An unchanged or unreadable invocation, mismatched snapshots or incomplete roster yields unknown. Use atomic writes, reject stale/out-of-order post observations and keep one receipt per restart.

## Call paths

Pre-shutdown and boot-resume capture the managed daemon’s systemd InvocationID using the existing command wrapper with a bounded deadline. Capture the post-roster outside the per-role kernel-boot guard so a same-boot restart still has a receipt. The outside executor keeps the runbook’s explicit background resume for unresolved sessions and invokes a readback through the same lifecycle command after any manual resumption. The native `plangraph resume-digest --role` reader at `rust/plangraph-cli/src/site/mod.rs:270` consumes the resulting receipt and prints exact session IDs and recovery or unknown without starting anything.

## Reuse

Reuse lifecycle host roster, local placement and session identity extraction and worker-core atomic record I/O. Share the versioned receipt type between producer and reader via the worker-core public module. Do not use the kernel boot guard or handoff pair as the restart-loss proof.

## Tests

- E1 · new · `rust/pg-spawnd/tests/daemon_restart_receipt.rs` · `same_boot_restart_publishes_pre_and_post_session_receipts`. Drive pre-shutdown and boot-resume commands in a fixture with an existing kernel boot record and two service InvocationIDs. Assert the exact old and new sessions, observer result and stable deduplication.
- B1 · new · `rust/plangraph-cli/tests/site_resume_restart.rs` · `resume_digest_reports_confirmed_loss_even_when_role_stays_live`. Run native resume-digest on real-format fixture receipts. Assert loss of the old exact ID and an evidenced recovery disposition, and that absent or unchanged invocation and incomplete rosters remain unknown.

## Non-goals

Preserve automatic boot recovery and retire/transfer rules. Keep this item’s readback separate from restart authorization.

## Acceptance

Run the card check. Verify the producer and reader with a same-kernel-boot, two-daemon-invocation fixture. Recheck exact ExecStart and ExecStop behavior in the installed unit on an authorized canary.

Update mapped reference docs and the capability entry, and add the item changelog fragment. Map new source in `docs-map.d/<fragment>.map`.
