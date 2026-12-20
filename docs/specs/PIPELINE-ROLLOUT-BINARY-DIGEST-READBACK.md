# PIPELINE-ROLLOUT-BINARY-DIGEST-READBACK

plan_source: supplied keeper digest for plangraph:PIPELINE-ROLLOUT-BINARY-DIGEST-READBACK
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: e4a6ea51ac84b275fa9c8d3775440ac83051a4ea75d3abf35cd378ee5414fc58
tree SHA-256: 727b7c035adca78779eca5378f3158d8d64a9c490d9d495266aad9c10da4efd6
evidence_after_deploy: Attach an exact-head successful receipt per rollout target with the observed controller CLI digest and a gate-command smoke result.

## Objective

Require matching run-time controller CLI artifact evidence on every rollout target before publishing success.

## Decision sources

Plan C4 requires evidence of the CLI used by the controller. `rust/plangraph-cli/src/host_sync_release.rs::verify_installed` compares bytes for every entry in a local receipt. `rust/plangraph-cli/src/host_sync_release/rollout.rs:174` already runs that readback before health and publication. The added check binds the required platform-specific controller CLI entry and the executable used by the rollout's controller probes to the selected release. Use the protected rollout head and artifact receipt, with build ancestry as validated by the existing release machinery. Compute the platform basename with `rust/plangraph-cli/src/host_sync_release.rs::executable("plangraph")`, which applies the executable suffix. Use `plangraph routing-policy required-seats`, the read-only command shipped by the prerequisite (`rust/plangraph-cli/src/routing_policy.rs::run`), for the deployed capability smoke.

## State and ownership

Keep verification inside the existing rollout transaction. Under the readback lock require the platform-specific `plangraph` artifact entry and verify the regular executable in the install directory. Report the observed digest alongside the build and activated heads. For configured probes whose program is the controller CLI, resolve using the probe's effective execution environment and require the verified installed executable before invoking it. Resolve bare names using that environment's PATH and use the installed absolute executable for the invocation. Compare canonical executable paths for direct CLI probes. Site health wrappers may still run after the built-in installed CLI proof. Missing, stale or ambiguous evidence aborts publication and uses the existing restore path.

## Call paths

Both manual readback and scheduled or manual `host-sync run` on both canary and following hosts use `readback::readback`. In `rollout_health.rs::binary_probe`, for the verified `plangraph` executable use argv `routing-policy required-seats` and send exactly `{"families":["xiaomi","gpt"],"writers":["google"]}` followed by a newline to stdin. Require exit 0 and JSON `[0,1]`, the first vector in `rust/plangraph-cli/tests/routing_policy.rs::required_seats_use_route_order_and_canonical_families`. Feed the small request through a rewound anonymous temporary file and `pg_worker_core::host_command::capture_with_stdin` under the existing health timeout. Use the candidate checkout and configured interpreter environment needed by `writer_families::python_command`, including its candidate-source lookup, and keep default `--version` smoke for other artifacts. Before the canary authorizes any follower, check its successful exact-head receipt. Every follower must still prove its own local bytes and command path. `--dry-run` reports the check and makes no claims about installed state.

## Reuse

Use `rust/plangraph-cli/src/host_sync_release.rs::verify_installed`, platform naming from `rust/plangraph-cli/src/host_sync_release.rs::executable`, `rollout_health::command`, and `rollout::Cycle`'s existing health and rollback sequence. Preserve the `binaries` digest mapping for dependents.

## Tests

`controller_cli_missing_from_receipt_refuses_readback` removes just the required artifact receipt row. `controller_cli_shadowed_in_probe_path_aborts_rollout` places an old executable first on the effective path while the intended bytes and release stamp are correct. Verify an attributable failed step and no new successful receipt. `controller_cli_readback_reports_verified_platform_digest` exercises the positive path and requires the controller artifact evidence on local rollout and manual readback. In `tests/host_sync_rollout.rs::Fixture::new`, expand fake Cargo metadata and targets to include both `fixture-bin` and `plangraph`. Build both executables. Have the plangraph fixture accept the exact argv and stdin above, emit `[0,1]` and fail on incorrect argv or input. The positive test proves it reaches that binary, then rejects wrong stdout, a nonzero exit and a version-only fixture. In `host_sync_rollout/false_alarm.rs::transient_binary_keeper_and_spawn_failures_are_retried`, retain the `plangraph` metadata entry when substituting `pg-spawnd` for `fixture-bin` and seed both fake release outputs. Preserve the existing replaced-binary and build-host transfer cases.

## Non-goals

Changing digest algorithms, broadening rollout hosts, or adding route and registry digests owned by the downstream receipt item.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test host_sync_rollout`. For the authorized rollout attach one successful record per selected host using its inventory ID, release head and artifact digest. Compare each to its platform build artifact. Invoke `routing-policy required-seats` with `{"families":["xiaomi","gpt"],"writers":["google"]}` on stdin and require `[0,1]` on stdout. This command reads a request and returns a selection without starting seats.
