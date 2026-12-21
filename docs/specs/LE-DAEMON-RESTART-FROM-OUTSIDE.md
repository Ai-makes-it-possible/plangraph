# LE-DAEMON-RESTART-FROM-OUTSIDE

- plan_source. Supplied keeper digest for `plangraph:LE-DAEMON-RESTART-FROM-OUTSIDE`.
- base commit. `38e38aaee`.
- card SHA-256. a0297b2c58b5fae2d82556fde5444788b5f4e0b70ae62e4cdb6b0d40cd316774
- tree SHA-256. 55aac3aa772d1b7d953b8c70d681d36f50379d8be44345d7d5636a37fef66da7
- evidence_after_deploy. On an approved planned restart, retain the outside executor record, daemon invocation IDs before and after, and recovery readback for the affected background sessions.

## Objective

Run Claude daemon maintenance from an outside executor and surface confirmed restart losses in resume-digest.

## Decision sources

D-5860, D-6143 and D-6763 explain the incident. Main already runs boot-resume and pre-shutdown outside the daemon dependency (`deploy/systemd/pg-fleet-lifecycle.service:3` and `deploy/systemd/pg-fleet-lifecycle.service:10`; `docs/SESSION-LIFECYCLE.md:126`). The remaining contract is an explicit outside-executor runbook and restart-loss attribution in the native resume digest.

### Open questions

- Q1. Which durable restart evidence should the digest consume? Default: systemd invocation change plus an existing pre-shutdown session inventory and current boot-resume outcome. Alternative: consume a typed planned-maintenance receipt written by the outside executor. Confirm whether pre-shutdown contains exact session IDs before dispatch; if it does not, add its producer and docs mapping to the write set.

The defaults below the choices are proposals for the driver. Confirm them before dispatch and update affected paths if the selected option changes the interface.

## State and ownership

The service manager owns daemon lifecycle. Correlate exact background session identities present before the invocation change with post-restart loss, resume or replacement. A role already served elsewhere remains visible as live without implying that its former session survived. Missing inventory or unrelated disappearance is unknown. The digest only reads existing evidence and creates no resume action.

## Call paths

Document using a tmux/host session or an outside transient service, then verify the built-in boot-resume and use the existing `claude --bg --resume` command for unresolved sessions. Extend `plangraph resume-digest --role` at `rust/plangraph-cli/src/site/mod.rs:270` to display confirmed restart losses and recovery disposition.

## Reuse

Use the existing lifecycle unit ordering and role/session journal. Keep Keeper and Git digest sections on the existing native path, and use exact session ID in restart correlation.

## Tests

- E1 · changed · `rust/plangraph-cli/tests/site_resume_cli.rs` · `resume_digest_reports_daemon_restart_loss_and_recovery`. Drive native digest against fixture pre/post inventories and invocation change. Assert the missing background session is reported despite another live row for its role and that resumed sessions show their disposition.
- B1 · changed · `rust/plangraph-cli/tests/site_resume_cli.rs` · `resume_digest_leaves_unproved_restart_loss_unknown`. Supply absent invocation evidence and unrelated exit. Verify no false restart-loss assertion and no session mutation.

## Non-goals

Preserve automatic boot recovery and retire/transfer rules. Keep this item’s readback separate from restart authorization.

## Acceptance

Run the card’s `check_cmd` and require each named case to run and pass. Record the live evidence listed above.

Update the mapped reference docs and the capability entry, and add the item changelog fragment. Map new source in `docs-map.d/<fragment>.map`.
