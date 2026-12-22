# HOST-DISK-SNAPSHOT-PRODUCER

- plan_source. Supplied sb3 order from pipeline-plan-1100 via attended-impl-1101 on 2026-12-21 at 10.33 UTC. SHA-256 7d44371456ab0e229f897bad9423c919ce43d08dd3a940be7c8de2ff0b74648b identifies the supplied order locator, key and item title.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. c4c2c93e9e4d5e356901afd153c58c2e7cb1c0d81ee58fe9a79e694e1d7c5d99
- tree SHA-256. d9f14ebe70613acc8c55695acf7234c5521b1f633ae76b84f610c3e40e37c33f
- evidence_after_deploy. Find the active publisher and recipient ownership, then attach a sanitized published snapshot and its matching watchdog alert after deploying the compatible reader first.

## Objective

Publish per-host measurements keyed by the sampled filesystem and verify that watchdog alerts report only consumers of that filesystem.

## Decision sources

- Order this after `FILESYSTEM-DISK-ALERTS`. The reader shipped in `84a6dff92`. Deploy the empty-list compatibility change to the reader before the publisher emits the distinction. The keyed schema and missing-device rule are in `docs/flow-watchdog.md:51–56`. A missing device stays unknown. A keyed observation wins over accompanying legacy fields.
- The supplied item calls the publisher external. Current main documents a Rust publisher and its local-only host row (`docs/flow-watchdog.md:220`, `flow_snapshot/live.rs::host_code`), while `deploy/manifest.toml` still describes an external collector dependency. Read back the active publisher unit or scheduled command, checkout and revision before dispatch. Keep `hosts` ancestry fields sourced as today. Bind every measurement to canonical host, actual probe path, filesystem ID and observation time.
- For each host, use its actual mounted filesystem identity and same-host observation for root, temporary storage and configured work mounts. Deduplicate aliases for one device. Omit unavailable devices from a keyed observation and attach only consumers measured for that host and device.
- Preserve measurement presence through `flow_collect/mod.rs::Disk` and `assemble`. An omitted `consumers` field is unknown. An explicit `consumers: []` records a completed measurement with zero entries. Preserve that presence through `flow_watchdog_hosts/disks.rs::Row::add` when grouping aliases. Any present measurement blocks local watermark fallback for its device, and reported entries keep the current merge and ranking rules. Only omissions and legacy rows are eligible for the existing same-device, fresh local watermark fallback. An explicitly empty hot sample keeps the bare alert behavior in `flow_watchdog_hosts/mod.rs` and emits no measured top list. Document the distinction in the producer and consumer contract.
- Open question. Which publisher is deployed? Default option is the checked-in Rust flow snapshot owner, using an existing host-local keyed observation source or a reviewed additive Rust publication from host-local probes. If an external owner publishes the live row, name its checkout and exact file names and move producer work there before dispatch. Keep the watchdog fixture in this repository. No second publisher.
- Open question. Who receives the active alert? Default option is the deployed orchestrator recipient resolved from the watchdog delivery configuration and checked against the current duty assignment. The other option is an operator-confirmed replacement through the existing delivery configuration. Keep that identity in the private rollout receipt.

## State and ownership

The host owning the mount owns its measurement. The publisher validates freshness and identity and atomically replaces the snapshot under the existing single-publisher contract (`flow_snapshot/mod.rs::write`). Missing or stale per-device readers do not synthesize recovery or suppress a valid sibling sample. The watchdog retains its existing transition keys, queued events and acknowledgements (`docs/flow-watchdog.md:70`).

## Call paths

- E1. `plangraph flow-snapshot --json` through `flow_snapshot/live.rs::collect`, `flow_collect/mod.rs::assemble` and `flow_snapshot/mod.rs::write`. Wire the sibling disk helper into `live.rs` with `#[path = "disks.rs"] mod disks;`, following its existing sibling test module.
- E2. The installed `flow-watchdog` binary groups consumed samples and attaches local fallback through `flow_watchdog_hosts/disks.rs::row` and `attach_local`.

## Reuse

Use the mount and disk probe helpers in `work_disks.rs::configured_mounts` and `mounted_space`, existing device-keyed consumer evidence from `disk_watermark.rs` where the host and device can be proved, and the existing watchdog fixture runner. Carry forward only the intent of the historical commits named in the item.

## Tests

- X1. E1, changed. cargo target plangraph_cli::flow_snapshot::live::tests::live_snapshot_omits_missing_device_and_keeps_exact_host_measurements. Asserts B1's result that the live collection boundary serializes separate hot root and work samples and leaves a failed device out without borrowing readings.
- X2. E2, changed. cargo target flow_watchdog_hosts::remote_root_sample_names_only_its_five_consumers. Asserts B2's result that the captured sanitized payload shows two hot filesystems and one missing device, with separate alerts, exactly the five root consumers on the root alert and no missing-device recovery.
- X3. E1, changed. cargo target flow_snapshot::snapshot_preserves_empty_and_omitted_disk_consumers. Asserts B1's result that the CLI assembly and publication retain a nonempty list and an explicitly empty list and leave an omitted list absent, in both the persisted snapshot and stdout.
- X4. E2, changed. cargo target flow_watchdog_hosts::explicit_empty_consumers_prevent_local_watermark_fallback. Asserts B2's result that a fresh watermark would populate an omitted local list but cannot populate an explicitly measured empty list, including when another alias sample for the same device omits the field.

## Non-goals

No reader threshold change, new timer, remote inference from local measurements or alert recipient reassignment.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Published device and consumer observations belong to the sampled host and filesystem, and publication preserves measurement presence. | X1 X3 |
| B2 | E2 | Remote root and work alerts stay separate and only missing local consumer data can use the watermark fallback. | X2 X4 |
| S1 | E1 E2 | The installed publisher emits the fixture schema and the active recipient receives a test witness. | judged: requires the deployed producer and recipient / capture keyed payload and exact device alert through the installed chain / sanitized payload and private delivery receipt |

Run the card's check command. Record the live acceptance rows through the authorized rollout owner.
