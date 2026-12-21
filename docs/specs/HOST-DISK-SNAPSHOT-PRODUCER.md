# HOST-DISK-SNAPSHOT-PRODUCER

- plan_source. Supplied sb3 order from pipeline-plan-1100 via attended-impl-1101 on 2026-12-21 at 10.33 UTC. SHA-256 7d44371456ab0e229f897bad9423c919ce43d08dd3a940be7c8de2ff0b74648b identifies the supplied order locator, key and item title.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 7203f2402c3ee0607d3a24e1c6e9bf25065bf87064af41141a2dfe3116a2e0fa
- tree SHA-256. de0e5852a5f3991b586c68dd2717fe157db9b6b257d2810ea7fd7a0469868b74
- evidence_after_deploy. Find the active publisher and recipient ownership, then attach a sanitized published snapshot and its matching watchdog alert after deploying the compatible reader first.

## Objective

Publish per-host measurements keyed by the sampled filesystem and verify that watchdog alerts report only consumers of that filesystem.

## Decision sources

- Order this after `FILESYSTEM-DISK-ALERTS`. The reader shipped in `84a6dff92`; verify the deployed reader supports keyed rows before changing the publisher. The schema and missing-device semantics are in `docs/flow-watchdog.md:48`. A missing device stays unknown. A keyed observation wins over accompanying legacy fields.
- The supplied item calls the publisher external. Current main documents a Rust publisher and its local-only host row (`docs/flow-watchdog.md:220`, `flow_snapshot/live.rs::host_code`), while `deploy/manifest.toml` still describes an external collector dependency. Read back the active publisher unit or scheduled command, checkout and revision before dispatch. Keep `hosts` ancestry fields sourced as today. Bind every measurement to canonical host, actual probe path, filesystem ID and observation time.
- For each host, use its actual mounted filesystem identity and same-host observation for root, temporary storage and configured work mounts. Deduplicate aliases for one device. Omit unavailable devices from an authoritative keyed observation, with no substitution from a sibling volume or collector machine. Attach consumers only when the measurement is bound to that same host and device. Preserve an empty measured list where that is the real observation and rank reported consumers by bytes through the reader.
- Open question. Which publisher is deployed? Default option is the checked-in Rust flow snapshot owner, using an existing host-local keyed observation source or a reviewed additive Rust publication from host-local probes. If an external owner publishes the live row, name its checkout and exact file names and move producer work there before dispatch. Keep the watchdog fixture in this repository. No second publisher.
- Open question. Who receives the active alert? Default option is the deployed orchestrator recipient resolved from the watchdog delivery configuration and checked against the current duty assignment. The other option is an operator-confirmed replacement through the existing delivery configuration. Keep that identity in the private rollout receipt.

## State and ownership

The host owning the mount owns its measurement. The publisher validates freshness and identity and atomically replaces the snapshot under the existing single-publisher contract (`flow_snapshot/mod.rs::write`). Missing or stale per-device readers do not synthesize recovery or suppress a valid sibling sample. The watchdog retains its existing transition keys, queued events and acknowledgements (`docs/flow-watchdog.md:70`).

## Call paths

- E1. `plangraph flow-snapshot --json` through `flow_snapshot/live.rs::collect` and `flow_snapshot/mod.rs::write`.
- E2. The installed `flow-watchdog` binary consuming the published snapshot through `flow_watchdog_hosts/disks.rs`.

## Reuse

Use the mount and disk probe helpers in `work_disks.rs::configured_mounts` and `mounted_space`, existing device-keyed consumer evidence from `disk_watermark.rs` where the host and device can be proved, and the existing watchdog fixture runner. Carry forward only the intent of the historical commits named in the item.

## Tests

- X1. E1, changed. cargo target plangraph_cli::flow_snapshot::live::tests::live_snapshot_omits_missing_device_and_keeps_exact_host_measurements. Asserts B1's result that the live collection boundary serializes separate hot root and work samples and leaves a failed device out without borrowing readings.
- X2. E2, changed. cargo target flow_watchdog_hosts::remote_root_sample_names_only_its_five_consumers. Asserts B2's result that the captured sanitized payload shows two hot filesystems and one missing device, with separate alerts, exactly the five root consumers on the root alert and no missing-device recovery.

## Non-goals

No reader threshold change, new timer, remote inference from local measurements or alert recipient reassignment.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Published device and consumer observations belong to the sampled host and filesystem. | X1 |
| B2 | E2 | Remote root and work alerts stay separate and missing data stays unknown. | X2 |
| S1 | E1 E2 | The installed publisher emits the fixture schema and the active recipient receives a test witness. | judged: requires the deployed producer and recipient / capture keyed payload and exact device alert through the installed chain / sanitized payload and private delivery receipt |

Run the card's check command. Record the live acceptance rows through the authorized rollout owner.
