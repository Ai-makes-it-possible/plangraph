# CLONES-GET-APPROVED-MACHINE-PATHS

plan_source. Supplied keeper digest for `plangraph:CLONES-GET-APPROVED-MACHINE-PATHS` in batch sb19-1102.
base commit. `00bd13543`.
card SHA-256. `9eb16589e30dff08acb64e14b910d86e56561648fec0b37b81074f077bf146a0`.
tree SHA-256. `b74de44bf863618d66c16065c905ceb204bf0ae23c5a49cf6913764821ba1f2e`.
evidence_after_deploy. Run the authorized dry run in a writer clone with the host record and retain the named missing-record failure from a disposable clone.

## Objective

Provision writer clones with the host's approved path record and make the corpus resolver report a missing record.

## Decision sources

The supplied digest names the host-owned machine-paths record and a bad repository-default fallback. `rust/worker-core/src/host_readiness_native.rs::clone_writer_checkout` is the tracked writer clone implementation, exposed at `rust/worker-core/src/bin/pg-host-readiness.rs:43`. The named starmaze_config resolver has no matching tracked source on this base. Locate its owner before wiring the consumer.

## State and ownership

Host configuration owns the single approved path record outside Git. Validate the real input before publishing a ready clone. Transfer an immutable snapshot or link as decided by the site. Avoid exposing the record through tracked files, diagnostics or committed Git objects. On missing or malformed input report the record location at the consuming boundary, and ensure the clone is not handed to a writer on a failed setup.

## Call paths

Extend the existing clone helper and its CLI to consume an explicit site-sourced record. Retain the clone helper's independent object store. Route the consumer's corpus_root and source_root through the clone's supplied record on its normal dry-run entry, with a specific error when missing. The resolver and clone launch callers outside this repository need their exact roots and revisions before implementation.

## Reuse

Use the existing canonical source and destination handling in `rust/worker-core/src/host_readiness_native.rs::clone_writer_checkout` and fixture at `rust/worker-core/tests/host_readiness/packed_clone.rs::workspace_write_probe_commits_in_an_independent_packed_clone`.

## Tests

| ID | Test | File | Status | Entry point and expected result |
| --- | --- | --- | --- | --- |
| E1 | `clone_writer_provisions_approved_corpus_record` | `rust/worker-core/tests/host_readiness/packed_clone.rs` | changed | Run the real clone helper and load fixture roots from the provisioned record through the selected resolver. |
| B1 | `clone_writer_missing_machine_record_names_expected_file` | `rust/worker-core/tests/host_readiness/packed_clone.rs` | changed | Run clone provisioning and the selected resolver with missing input and verify the named file and explicit failure. |

## Non-goals

Keep actual machine values in site configuration and preserve the clone's current Git behavior.

## Acceptance

Run from the checkout root.

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p pg-worker-core --test host_readiness clone_writer
```



## Open questions

- Q1. Which checkout owns starmaze_config and which fleet clone creation commands must receive the approved record? Options are integrate the tracked host-readiness helper plus the external resolver rollout, or route through an already existing owner-provided provisioner. Default is require owner checkout and call sites before claiming full delivery.
- Q2. How should clones receive updates? Options are an atomic private copy at creation, or a verified host-managed link. Default is a private copy with an explicit failure naming the record, pending site approval.
