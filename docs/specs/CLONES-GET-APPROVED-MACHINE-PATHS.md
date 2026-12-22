# CLONES-GET-APPROVED-MACHINE-PATHS

- plan_source. Supplied keeper digest for `plangraph:CLONES-GET-APPROVED-MACHINE-PATHS` in batch sb19-1102. SHA-256 of the reviewed input aa8804b59cac813ea7b48fc0f15f0b6cc24f75c37792eab3cf6d55432cce4473
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. a856c94ebeea508d106ee62d455ba662d10608048c23950bc3ae897780f900e1
- tree SHA-256. 1137f34455ee7a5f5a4b02c8cdde29256de948d577f65692092be87c6ba9f3f1
- evidence_after_deploy. Run the authorized dry run in a writer clone with the host record and retain the named missing-record failure from a disposable clone.

## Objective

Provision writer clones with the host's approved path record and make the corpus resolver report a missing record.

## Decision sources

**Claim status: UNCLAIMABLE.** Corpus resolver and all fleet clone callers must be verified. The card stays out of READY until the owner lands the prerequisites and the packet is amended.

The supplied digest names the host-owned machine-paths record and a bad repository-default fallback. `rust/worker-core/src/host_readiness_native.rs::clone_writer_checkout` is the tracked writer clone implementation, exposed at `rust/worker-core/src/bin/pg-host-readiness.rs:43`. The corpus resolver has no matching tracked source on this base. Locate its owner before wiring the consumer.

## State and ownership

The host site owns the approved path record. Verify it before cloning. Provision the checkout and private copied record in one sibling staging directory on the same filesystem. Publish by a no-replace rename after successful clone, record installation and validation. Failure removes only the attempt-owned directory, leaving destination absent or its prior unrelated content unchanged. A failed temporary cleanup leaves an attempt directory excluded from ready-clone discovery. The consumer reports its missing record without falling back to repository defaults.

## Call paths

Extend the actual tracked clone entry and its CLI. Preserve independent clone object storage and stage the record before an admitted destination can appear. Route corpus_root and source_root through the owner's real dry-run invocation after the external consumer and rollout paths are verified.

- E1. Exercise `clone_writer_provisions_approved_corpus_record` at its entry point described below.
- E2. Exercise `clone_writer_missing_machine_record_names_expected_file` at its entry point described below.

## Reuse

A legacy no-growth ceiling records a file already above the 400-line guidance at the pinned base. In that file make only in-place replacements or extractions, with no net growth. Keep added behavior in the scoped bounded files. A lower specific ceiling in the tree governs a file being split by this slice.

Use the existing canonical source and destination handling in `rust/worker-core/src/host_readiness_native.rs::clone_writer_checkout` and fixture at `rust/worker-core/tests/host_readiness/packed_clone.rs::workspace_write_probe_commits_in_an_independent_packed_clone`.

## Tests

Every named test below is new. The renderer’s `changed` marker applies to every test added by this implementation. The per-test annotation gives the file status.

- X1. E1, changed. cargo target host_readiness::packed_clone::clone_writer_provisions_approved_corpus_record. Asserts B1's outcome. `rust/worker-core/tests/host_readiness/packed_clone.rs` (new test, changed file).
- X2. E2, changed. cargo target host_readiness::packed_clone::clone_writer_missing_machine_record_names_expected_file. Asserts B2's outcome. `rust/worker-core/tests/host_readiness/packed_clone.rs` (new test, changed file).

## Non-goals

Keep actual machine values in site configuration and preserve the clone's current Git behavior.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Run the real clone helper and load fixture roots from the provisioned record through the selected resolver. | X1 |
| B2 | E2 | Run clone provisioning with a missing record and inject a post-clone copy failure. Assert the named missing file, no ready-looking destination, and unchanged prior unrelated directories. Check the corpus resolver error through the agreed owner fixture. | X2 |

Run the card check from the checkout root.

```sh
# X1 clone_writer_provisions_approved_corpus_record
# X2 clone_writer_missing_machine_record_names_expected_file
if true; then printf '%s\n' 'UNCLAIMABLE - corpus resolver and all fleet clone callers must be verified' >&2; exit 1; fi
```

The activation check must run each named executable case with its exact target and test filter and require a passing result for each X row before release.
After the owner and paths are pinned, run cargo test --locked --manifest-path rust/Cargo.toml -p pg-worker-core --test host_readiness clone_writer.

The heldout check carries the same hold. At activation replace it with an independent regression for this card’s declared risks and require a named passing result.

## Open questions

- Q1. Which checkout owns the corpus resolver and which fleet clone creation commands must receive the approved record? Options are integrate the tracked host-readiness helper plus the external resolver rollout, or route through an already existing owner-provided provisioner. Default is require owner checkout and call sites before claiming full delivery.
- Q2. How should clones receive updates? Options are an atomic private copy at creation, or a verified host-managed link. Default is a private copy with an explicit failure naming the record, pending site approval.
