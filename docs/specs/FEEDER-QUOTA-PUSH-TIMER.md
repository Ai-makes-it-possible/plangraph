# FEEDER-QUOTA-PUSH-TIMER

- plan_source. Supplied item contract in spec batch sb6. D-6826, pr16 slice 6, FEEDER-QUOTA-CENTER-SNAPSHOT-READ. SHA-256 of the supplied title 7914f17fdf45059d89e4e42f94794f4e7362b80922116577eea2c3421cb3c7c2
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 869053365f883399258b7bca030a9bedf46eeb6c684d439eb3adb73bfdbe2c50
- tree SHA-256. 9dcd1bdedb4652796587e4ceb146cbe295e5ab80a7a65cc4069bc8e5891d6340
- evidence_after_deploy. Record the release changelog. During the separately authorized rollout, retain one successful coordinator timer and matching worker reader result.

## Objective

Publish usable center quota snapshots on a coordinator timer, leaving each worker's observation age decision to its reader.

## Decision sources

The supplied slice keeps the center snapshot shape, source observation timestamp, guarded destination and per-worker timer. The publisher requires a syntactically parseable set with at least one usable Codex observation. An old usable observation is publishable. The receiving feeder alone applies quota_max_age_seconds and quota_facts_max_age_seconds from its own policy, as documented at docs/writer-feeder.md:226–237 and implemented by feeder/quota.rs::center_rows. Source commit d0359cd0e on a historical lane supplies the publisher predecessor. Its publication files are absent at the pinned base. Reconcile it with 8ff6ec946 and 84671f750, applying the supplied removal of worker_limit and FEEDER_POLICY coupling.

## State and ownership

Publication owns only the complete private envelope with observed_at and rows. Preserve original row timestamps and use the export timestamp only for the envelope. Encode and validate before starting transport. A successful write replaces the destination atomically with restrictive permissions. Empty, malformed, failed or interrupted publication leaves the previous good snapshot available. Export and push produce equivalent bytes for fixed inputs. Preserve argv validation, bounded subprocess execution and existing SSH transport conventions.

## Call paths

- E1. Route plangraph quota --export and --push from feeder/quota.rs::run_status into quota_publish.rs::Options and split_options. The coordinator unit uses the per-instance existing host-link input and native push command after the pr2 coverage prerequisite. Keep the optional center database input from the existing quota reader.
- E2. Drive feeder/quota.rs::rows_for_host against the existing center file path on the worker. The worker's feeder timer and reader policy stay on the receiving host.

## Reuse

Reuse feeder/adapters.rs::quota_snapshots for the source, the existing center decoder and private atomic writes. Reuse the historical fake-SSH test coverage. Keep quota status and pool readouts compatible.

## Tests

- X1. E1, changed. cargo target plangraph_cli::push_streams_the_snapshot. Asserts B1's result. Fake SSH verifies validated destination and exact bytes, transport errors are surfaced, and rejected destinations never invoke SSH. Assert the shipped service contains no FEEDER_POLICY.
- X2. E2, changed. cargo target plangraph_cli::a_snapshot_older_than_the_workers_limit_is_pushed_and_refused_by_the_reader_not_the_publisher. Asserts B2's result. Round-trip with a fresh envelope and a four-hour usable row. The six-hour reader accepts and the three-hour reader refuses. Also cover export_writes_the_snapshot_the_center_file_reader_accepts and an_empty_or_unparseable_snapshot_is_never_pushed.

## Non-goals

The rollout item owns unit installation and activation. Pr2 owns the manifest and initial tracked unit pair. Before dispatch, pr2 lands both templates and their manifest entry together, with no live timer enablement, and supplies canonical docs-map coverage for both. The coverage test rejects both a bare manifest entry and bare unit files (rust/plangraph-cli/src/deploy_manifest/mod.rs:332–348). This slice updates the delivered templates and leaves deploy/manifest.toml in forbid_paths.

D-7207 keeps Python frozen. Implement behavior and tests in Rust.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --lib feeder::quota && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test deploy_manifest`.

Require the green pr2 head with the paired unit and manifest changes before work starts. Check the final manifest against both updated tracked templates. Coordinate deploy/systemd/README.md ownership with STABILITY-W5; sequence the PRs on main.

| Row | Entry point | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Fake SSH verifies validated destination and exact bytes, transport errors are surfaced, and rejected destinations never invoke SSH. Assert the shipped service contains no FEEDER_POLICY. | X1 |
| B2 | E2 | Round-trip with a fresh envelope and a four-hour usable row. The six-hour reader accepts and the three-hour reader refuses. Also cover export_writes_the_snapshot_the_center_file_reader_accepts and an_empty_or_unparseable_snapshot_is_never_pushed. | X2 |

## Open questions

- What cadence and target input should the coordinator use? Default: carry forward the historical template's five-minute cadence and per-instance host-link input. Option: use a coordinator-specific cadence approved for the workers' envelope limit.

Defaults are proposals for design approval. Dispatch waits for approval of choices that change scope or authority.

## Documentation coverage

Create one canonical fragment per numbered rule. Each fragment path in the tree is the lowercase SHA-256 of its source path followed by .map. Write the corresponding rule with one trailing newline.

1. `rust/plangraph-cli/src/feeder/quota_publish.rs -> docs/writer-feeder.md`

These mappings are required from the prerequisite before dispatch. The prerequisite may already provide equivalent coverage through a serving glob. Verify the actual fragments and record their paths when re-pinning the card.

1. `deploy/systemd/pg-quota-facts@.service -> deploy/systemd/README.md`
2. `deploy/systemd/pg-quota-facts@.timer -> deploy/systemd/README.md`
