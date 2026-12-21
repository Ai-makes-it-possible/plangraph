# LOCAL-RELEASE-RECEIPT-READ-INSIDE-KEEPER

- plan_source: Supplied Keeper brief for `plangraph:LOCAL-RELEASE-RECEIPT-READ-INSIDE-KEEPER`.
- base commit: `20cecda0bf7ac62f33625362bef50fc3af294d11`
- card SHA-256: 4dfc189233310a981f45302e8afe7efecc03a015aae36a28bfd0fac31ac5ee32
- tree SHA-256: 21ab6814ac8e41ed55616b33a2dd037974942b34cfea2a3230b712c25458136c
- evidence_after_deploy: Compare the local host entry in the fleet receipt report with its installed receipt and check the corresponding Keeper deployment observation.

## Objective

Read verified local release receipts when Keeper calls the fleet collector inside its interpreter.

## Decision sources

`fleet.rs::collect` identifies the local host using the resolved registry self ID. Resolve the `plangraph` executable on that host's registered PATH, with the release installation directory as a fallback. Use the inherited PATH when the registry supplies none.

## State and ownership

`fleet.rs::collect_with` retains the existing bounded parallel reads and read-only receipt schema. An unavailable executable or invalid receipt leaves the host entry null.

## Call paths

`refresh_preview/release.rs::snapshot` and `fleet.rs::run` both call the fleet read. They use the same `host-sync --check-release ROOT --current` argv and artifact receipt environment.

## Reuse

Share the command arguments and executable name with the remote lookup. Use `host_sync.rs::resolve_bin_dir` for the local release directory and `host_command.rs::output_before` for the common deadline.

## Tests

`local_receipt_uses_the_registry_path_from_a_non_cli_process` calls the real collector from the Rust test executable with a verified receipt fixture on the registry host's PATH. The base launches the test harness in place of the installed command and returns null. The release installation integration fixture runs the real check command through its installed wrapper.

## Non-goals

Keep the existing receipt schema, SSH routing and deployment policy.

## Acceptance

```sh
cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --lib local_receipt_uses_the_registry_path_from_a_non_cli_process
```
