# WORKTREES-ONE-ROOT-PER-HOST

plan_source: Supplied WORKTREES-ONE-ROOT-PER-HOST digest and its placement incident.
base commit: 00bd13543
card SHA-256: a78b80547e0c7d0d00901e26f77ca633d0b78f1ed6187e506bc1d8424d6f2e8f
tree SHA-256: 24fc6afc2437651b5b49a2eacbbb557c504ca667e3c848470f8758247a54d4aa
evidence_after_deploy: On every enrolled host, record the profile, the selected filesystem and the canonical paths of a writer, train and review checkout. Record the external adapter cutover and the before and after outside-root reports.

## Objective

Route each new writer, train, review and adapter checkout through the configured work-root policy on its owning host.

## Decision sources

Read the registered host worktree setting and enrolled host profile. Reuse the drive policy, its floor and configured ordering from rust/worker-core/src/work_disks.rs. The checked-in placement library already handles project and kind under resolved mounts. At base, rust/worker-core/src/work_disks/placement.rs::checkout_tempdir still permits an unconfigured temporary parent, and rust/worker-core/src/workspace_launch.rs still resolves a project registry path directly. This slice closes the production exceptions. Preserve the separate Cargo disk policy in the build-pool spec.

## State and ownership

The destination host resolves the root before creating anything. Pass the admitted parent through creation and registration. Retries retain the existing checkout's canonical location instead of choosing a fresh disk. Reject aliases and escaping paths. Use explicit caller intent. The proposed strict managed allocator requires an eligible configured mount and refuses unavailable or absent configuration before creating directories or registry rows. Keep checkout_tempdir's current fallback for explicit local or test-only creation, including repo-sync refresh scratch (rust/pg-repo-sync/src/refresh.rs:98). A missing configuration never selects the fallback on an enrolled production path. Leave old copies in place and use the existing scanner to inventory them. The registry and cleanup items own cross-host placement affinity and reaping after enrollment.

## Call paths

E1 adds an explicit managed tempdir entry alongside rust/worker-core/src/work_disks/placement.rs::checkout_tempdir and a corresponding managed Disposable constructor. Route enrolled train creation from land/git.rs, land/docs_fold_git.rs and land/finish_data.rs and enrolled review creation from cli_review_checkout.rs through the strict entry. The deciding input is the registered production checkout on the receiver, never the incidental existence of an environment setting or a temporary directory. Keep the existing explicit local-only entry for unregistered fixture or scratch use and refuse requests that claim enrollment without a resolvable registered host/project identity. E2 covers registered workspace launches and native writer admission in rust/pg-spawnd/src/native_writer_commands.rs::execute, which currently constructs a flat run path or falls back to the run directory. Native launch records the admitted project parent before executing the request. E3 covers the plangraph work-root adapter door and the outside-root report. Require the external project's writer clone and train scripts to consume E3 in an independently pinned and reviewed checkout. The supplied digest names those scripts, and neither script exists in this base.

## Reuse

Call the exported work_disks helpers from workspace and CLI code. Call the existing Disposable methods for the train and review creation paths. Keep cleanup through the existing hygiene service.

## Tests

| Test | Entry | Case | File | Label | Named test or probe | Expected result |
| --- | --- | --- | --- | --- | --- | --- |
| X1 | E1 | B1 | `rust/worker-core/tests/work_disks/admission.rs` | changed | `managed_checkout_refuses_unconfigured_and_picks_ordered_eligible_root` | Drive strict production allocation with a missing configuration and two configured mount fixtures. Require refusal with no checkout or registry row, then require the requested kind below the selected eligible root. Drive the explicit local scratch entry with the same missing configuration and require the existing temp fallback. |
| X2 | E2 | B1 | `rust/worker-core/src/workspace_launch_path_tests.rs` | changed | `registered_workspace_uses_the_admitted_project_runs_root` | Launch a registered fixture with a legacy root elsewhere. Verify creation and reuse at the admitted root, plus refusal if it disappears. |
| X3 | E3 | B1 | `rust/plangraph-cli/tests/site_host_run/work_root.rs` | changed | `adapter_creates_under_managed_root_and_reports_outside_copy` | Drive the adapter CLI with a Git fixture. Verify the actual checkout parent and outside report, distinguishing a legacy fixture from the new copy. |
| X4 | E2 | B1 | `rust/pg-spawnd/tests/native_writer.rs` | changed | `native_run_records_project_root_before_creating_checkout` | Launch a fixture native writer from a configured work mount and require its recorded cwd and actual checkout to share the managed project runs parent. Refuse an unavailable mount before checkout creation. |

## Non-goals

Legacy migration is a separately approved operation. Preserve root-only local development and test helpers. External adapter edits require their own repository card.

## Acceptance

Run the card command. Compare each new checkout with the resolved root on its owning host and require zero new copies outside. Record a hygiene removal under the new layout when eligible. The external adapter must show actual writer clone and train creation under the managed layout.

```sh
sh -ec 'one() { result=$(cargo test --offline --locked --manifest-path rust/Cargo.toml -p "$@") || { printf "%s\n" "$result"; return 1; }; printf "%s\n" "$result"; printf "%s\n" "$result" | grep -Eq "^test result: ok[.] 1 passed; 0 failed; 0 ignored;"; }; one pg-worker-core --features test-support --test work_disks managed_checkout_refuses_unconfigured_and_picks_ordered_eligible_root; one pg-worker-core --features test-support --lib registered_workspace_uses_the_admitted_project_runs_root; one plangraph-cli --test site_host_run adapter_creates_under_managed_root_and_reports_outside_copy; one pg-spawnd --test native_writer_work_root native_run_records_project_root_before_creating_checkout'
```

## Open questions

- Q1. Does one root per host mean an ordered set of eligible mounts hosting one layout, or an invariant single canonical mount across requests? Default: one layout with the configured per-request drive selection, with a stable location for each admitted checkout.
- Q2. How should external adapters cut over? Options: a separate owner-approved card after the CLI lands, or a cross-repository paired rollout. Default: separate card with a pinned owner checkout.
